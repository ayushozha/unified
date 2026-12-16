//! Optional retained presentation for WebGPU-backed windows.

use anyhow::{Result, bail};
use wasmer::{
    ExternType, Function, FunctionEnv, FunctionType, Imports, Module, StoreMut, Type, Value,
};

use crate::{WEBGPU_MODULE_NAME, env::WebGpuEnv};

pub(crate) const REQUEST: &str = "wgpuRetainedPresentationRequest";

const BACKING_IS_WRITABLE: u32 = 4;

fn unsupported(operation: u32) -> u32 {
    u32::from(operation == BACKING_IS_WRITABLE)
}

pub(crate) fn register(
    module: &Module,
    store: &mut StoreMut<'_>,
    env: &FunctionEnv<WebGpuEnv>,
    imports: &mut Imports,
) -> Result<()> {
    for entry in module
        .imports()
        .filter(|entry| entry.module() == WEBGPU_MODULE_NAME && entry.name() == REQUEST)
    {
        let ExternType::Function(wanted) = entry.ty() else {
            bail!("retained presentation request is not a function");
        };
        let signature = FunctionType::new([Type::I32; 4], [Type::I32]);
        // A bare WebAssembly.Module in a browser worker has no introspectable
        // function signatures. Wasmer represents those imports as () -> ().
        let untyped = cfg!(target_arch = "wasm32")
            && wanted.params().is_empty()
            && wanted.results().is_empty();
        if *wanted != signature && !untyped {
            bail!(
                "retained presentation request has signature {wanted}, this build provides {signature}"
            );
        }
        let function = Function::new_with_env(store, env, signature, |env, values| {
            let operation = values[0].unwrap_i32() as u32;
            #[cfg(target_os = "macos")]
            let result = crate::native::autoreleased(|| {
                metal::dispatch(
                    env,
                    operation,
                    values[1].unwrap_i32() as u32,
                    values[2].unwrap_i32() as u32,
                    values[3].unwrap_i32() as u32,
                )
            });
            #[cfg(not(target_os = "macos"))]
            let result = {
                let _ = env;
                unsupported(operation)
            };
            Ok(vec![Value::I32(result as i32)])
        });
        imports.define(WEBGPU_MODULE_NAME, REQUEST, function);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) use metal::{LayerContent, Transaction};

#[cfg(target_os = "macos")]
mod metal {
    use wasmer::{FunctionEnvMut, MemoryView};

    use super::{BACKING_IS_WRITABLE, WebGpuEnv, unsupported};

    const CAPABILITIES: u32 = 0;
    const CREATE_BACKING: u32 = 1;
    const COMMIT: u32 = 2;
    const DETACH: u32 = 3;
    const TRANSACTION_BYTES: usize = 40;
    const LAYER_BYTES: usize = 88;
    const MAX_LAYERS: usize = 4096;
    const LAYERS_RGBA8: u32 = 1;

    pub(crate) enum LayerContent {
        Color([f32; 4]),
        Texture {
            handle: u32,
            source: [f32; 4],
            nearest: bool,
        },
    }

    pub(crate) struct Layer {
        pub(crate) node: u64,
        pub(crate) item: u64,
        pub(crate) destination: [f32; 4],
        pub(crate) clip: [f32; 4],
        pub(crate) content: LayerContent,
    }

    impl Layer {
        fn decode(record: &[u8; LAYER_BYTES]) -> Option<Self> {
            let u32_at =
                |offset: usize| u32::from_le_bytes(record[offset..offset + 4].try_into().unwrap());
            let u64_at =
                |offset: usize| u64::from_le_bytes(record[offset..offset + 8].try_into().unwrap());
            let floats_at =
                |offset| std::array::from_fn(|i| f32::from_bits(u32_at(offset + i * 4)));
            let source: [f32; 4] = floats_at(56);
            let color: [f32; 4] = floats_at(72);
            if source
                .into_iter()
                .chain(color)
                .any(|v| !(0.0..=1.0).contains(&v))
            {
                return None;
            }
            let kind = u32_at(20);
            let content = match (kind, u32_at(16)) {
                (0, 0) => LayerContent::Color(color),
                (1 | 2, handle) if handle != 0 => LayerContent::Texture {
                    handle,
                    source,
                    nearest: kind == 2,
                },
                _ => return None,
            };
            Some(Self {
                node: u64_at(0),
                item: u64_at(8),
                destination: floats_at(24),
                clip: floats_at(40),
                content,
            })
        }
    }

    pub(crate) struct Transaction {
        pub(crate) generation: u64,
        pub(crate) base_revision: u64,
        pub(crate) revision: u64,
        pub(crate) scale: f32,
        records: Vec<[u8; LAYER_BYTES]>,
    }

    impl Transaction {
        fn read(memory: MemoryView<'_>, address: u32) -> Option<Self> {
            if address == 0 || !address.is_multiple_of(8) {
                return None;
            }
            let mut header = [0; TRANSACTION_BYTES];
            memory.read(u64::from(address), &mut header).ok()?;
            let read_u32 =
                |offset: usize| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
            let read_u64 =
                |offset: usize| u64::from_le_bytes(header[offset..offset + 8].try_into().unwrap());
            let generation = read_u64(0);
            let base_revision = read_u64(8);
            let revision = read_u64(16);
            let count = read_u32(24) as usize;
            let records_address = read_u32(28);
            let scale = f32::from_bits(read_u32(32));
            if generation == 0
                || revision <= base_revision
                || count == 0
                || count > MAX_LAYERS
                || records_address == 0
                || !records_address.is_multiple_of(8)
                || !(0.25..=8.0).contains(&scale)
                || read_u32(36) != 0
            {
                return None;
            }
            let mut records = vec![[0; LAYER_BYTES]; count];
            memory
                .read(u64::from(records_address), records.as_flattened_mut())
                .ok()?;
            Some(Self {
                generation,
                base_revision,
                revision,
                scale,
                records,
            })
        }

        pub(crate) fn layers(&self) -> impl ExactSizeIterator<Item = Option<Layer>> {
            self.records.iter().map(Layer::decode)
        }
    }

    pub(super) fn dispatch(
        env: FunctionEnvMut<'_, WebGpuEnv>,
        operation: u32,
        object: u32,
        argument: u32,
        extra: u32,
    ) -> u32 {
        let data = env.data();
        let Some(host) = data.host.as_ref() else {
            return unsupported(operation);
        };
        if !host.ctx.renderer_retained_presentation || host.is_terminated() {
            return unsupported(operation);
        }
        match operation {
            CAPABILITIES if extra == 0 => {
                if host.retained_supported(object, argument) {
                    LAYERS_RGBA8
                } else {
                    0
                }
            }
            CREATE_BACKING => host.create_retained_backing(object, argument, extra),
            COMMIT if extra == 0 => {
                let commit = data
                    .memory
                    .as_ref()
                    .and_then(|memory| Transaction::read(memory.view(&env), argument));
                u32::from(
                    commit.is_some_and(|transaction| host.retained_present(object, &transaction)),
                )
            }
            DETACH if argument == 0 && extra == 0 => {
                host.retained_hide(object);
                0
            }
            BACKING_IS_WRITABLE if argument == 0 && extra == 0 => {
                u32::from(host.retained_can_recycle(object))
            }
            _ => 0,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{Layer, LayerContent, Transaction};
        use wasmer::{Memory, MemoryType, Store};

        #[test]
        fn transaction_reads_wasm32_header_and_records() {
            let mut store = Store::default();
            let memory = Memory::new(&mut store, MemoryType::new(1, None, false).unwrap()).unwrap();
            let view = memory.view(&store);

            let mut header = [0; 40];
            for (target, value) in header[..24]
                .as_chunks_mut::<8>()
                .0
                .iter_mut()
                .zip([3u64, 5, 6])
            {
                *target = value.to_le_bytes();
            }
            for (target, value) in
                header[24..]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip([1u32, 64, 2.0f32.to_bits(), 0])
            {
                *target = value.to_le_bytes();
            }
            view.write(8, &header).unwrap();

            let mut record = [0; 88];
            record[..8].copy_from_slice(&0x1_0000_0017u64.to_le_bytes());
            record[8..16].copy_from_slice(&0x2_0000_001du64.to_le_bytes());
            record[16..20].copy_from_slice(&42u32.to_le_bytes());
            record[20..24].copy_from_slice(&2u32.to_le_bytes());
            for (target, value) in record[24..72].as_chunks_mut::<4>().0.iter_mut().zip([
                12.0f32, 8.0, 48.0, 32.0, 2.0, 4.0, 64.0, 36.0, 0.25, 0.5, 0.75, 0.5,
            ]) {
                *target = value.to_le_bytes();
            }
            view.write(64, &record).unwrap();

            let update = Transaction::read(memory.view(&store), 8).unwrap();
            assert_eq!(
                (update.generation, update.base_revision, update.revision),
                (3, 5, 6)
            );
            assert_eq!(update.scale, 2.0);
            let layer = update.layers().next().unwrap().unwrap();
            assert_eq!((layer.node, layer.item), (0x1_0000_0017, 0x2_0000_001d));
            assert_eq!(layer.destination, [12.0, 8.0, 48.0, 32.0]);
            assert_eq!(layer.clip, [2.0, 4.0, 64.0, 36.0]);
            let LayerContent::Texture {
                handle,
                source,
                nearest,
            } = layer.content
            else {
                panic!("expected a texture layer");
            };
            assert_eq!(handle, 42);
            assert_eq!(source, [0.25, 0.5, 0.75, 0.5]);
            assert!(nearest);

            assert!(Transaction::read(memory.view(&store), 9).is_none());
            view.write(36, &0xfff8u32.to_le_bytes()).unwrap(); // Steps outside guest memory.
            assert!(Transaction::read(memory.view(&store), 8).is_none());
            view.write(36, &64u32.to_le_bytes()).unwrap();
            view.write(44, &1u32.to_le_bytes()).unwrap(); // Reserved field.
            assert!(Transaction::read(memory.view(&store), 8).is_none());
        }

        #[test]
        fn layer_rejects_invalid_kind_and_backing_pairs() {
            let mut record = [0; 88];
            record[72..76].copy_from_slice(&0.25f32.to_le_bytes());
            assert!(matches!(
                Layer::decode(&record).unwrap().content,
                LayerContent::Color([0.25, 0.0, 0.0, 0.0])
            ));
            record[16..20].copy_from_slice(&42u32.to_le_bytes());
            assert!(Layer::decode(&record).is_none());
            record[20..24].copy_from_slice(&3u32.to_le_bytes());
            assert!(Layer::decode(&record).is_none());
            record[20..24].copy_from_slice(&1u32.to_le_bytes());
            record[16..20].fill(0);
            assert!(Layer::decode(&record).is_none());
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use crate::WebGpuCtx;
    use wasmer::{AsStoreMut, Instance, Module, Store};

    #[test]
    fn extension_imports_bind_and_fall_back_without_an_opt_in() {
        let mut store = Store::default();
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
                    (import "wasmer_webgpu_v0" "wgpuRetainedPresentationRequest" (func $request (param i32 i32 i32 i32) (result i32)))
                    (import "wasmer_webgpu_v0" "wasmer_wgpu_abi_version" (func $version (result i32)))
                    (memory (export "memory") 1)
                    (export "version" (func $version))
                    (func (export "run") (result i32)
                        i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $request
                        i32.const 1 i32.const 0 i32.const 16 i32.const 16 call $request
                        i32.or
                        i32.const 2 i32.const 0 i32.const 8 i32.const 0 call $request
                        i32.or
                        i32.const 3 i32.const 0 i32.const 0 i32.const 0 call $request
                        i32.or
                        i32.const -1 i32.const 0 i32.const 0 i32.const 0 call $request
                        i32.or
                        i32.const 4 i32.const 0 i32.const 0 i32.const 0 call $request
                        i32.xor))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let extension = WebGpuCtx::default().extension();
        let (imports, state) = extension
            .additional_imports(&module, &mut store.as_store_mut())
            .unwrap();
        let instance = Instance::new(&mut store, &module, &imports).unwrap();
        extension
            .configure_instance(&module, &mut store.as_store_mut(), &instance, None, state)
            .unwrap();
        let run = instance
            .exports
            .get_typed_function::<(), i32>(&store, "run")
            .unwrap();
        assert_eq!(run.call(&mut store).unwrap(), 1);
        let version = instance
            .exports
            .get_typed_function::<(), i32>(&store, "version")
            .unwrap();
        assert_eq!(
            version.call(&mut store).unwrap() as u32,
            crate::WEBGPU_ABI_VERSION
        );
    }

    #[test]
    fn extension_rejects_a_mismatched_signature() {
        let mut store = Store::default();
        let module = Module::new(
            &store,
            wat::parse_str(
                r#"(module
                    (import "wasmer_webgpu_v0" "wgpuRetainedPresentationRequest" (func (param i32) (result i32))))"#,
            )
            .unwrap(),
        )
        .unwrap();
        let extension = WebGpuCtx::default().extension();
        assert!(
            extension
                .additional_imports(&module, &mut store.as_store_mut())
                .is_err()
        );
    }
}
