use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Arc, Mutex};

use crate::surface::{
    RetainedContent, RetainedLayer, RetainedMetalBacking, RetainedMetalPresenter,
    RetainedMetalTransaction,
};

#[repr(C)]
struct CocoaLayer {
    node: u64,
    item: u64,
    surface: *mut c_void,
    kind: u32,
    destination: [f32; 4],
    clip: [f32; 4],
    source: [f32; 4],
    color: [f32; 4],
}

impl CocoaLayer {
    fn validated(layer: &RetainedLayer) -> Option<Self> {
        if layer
            .destination
            .into_iter()
            .chain(layer.clip)
            .any(|value| !value.is_finite() || value.abs() > 1.0e8)
            || layer.destination[2] <= 0.0
            || layer.destination[3] <= 0.0
            || layer.clip[2] < 0.0
            || layer.clip[3] < 0.0
        {
            return None;
        }
        let normalized = |values: &[f32; 4]| values.iter().all(|v| (0.0..=1.0).contains(v));
        let (kind, surface, source, color) = match &layer.content {
            RetainedContent::Color(color) if normalized(color) => {
                (0, ptr::null_mut(), [0.0; 4], *color)
            }
            RetainedContent::Texture {
                backing,
                source,
                nearest,
            } if normalized(source)
                && source[2] > 0.0
                && source[3] > 0.0
                && source[0] + source[2] <= 1.00001
                && source[1] + source[3] <= 1.00001 =>
            {
                (
                    if *nearest { 2 } else { 1 },
                    backing.io_surface().as_ptr(),
                    *source,
                    [0.0; 4],
                )
            }
            _ => return None,
        };
        Some(Self {
            node: layer.node,
            item: layer.item,
            surface,
            kind,
            destination: layer.destination,
            clip: layer.clip,
            source,
            color,
        })
    }
}

unsafe extern "C" {
    fn wasmer_gui_cocoa_scene_create(view: *mut c_void) -> *mut c_void;
    fn wasmer_gui_cocoa_scene_metal_layer(scene: *mut c_void) -> *mut c_void;
    fn wasmer_gui_cocoa_scene_present(
        scene: *mut c_void,
        layers: *const CocoaLayer,
        count: usize,
        width: f64,
        height: f64,
        scale: f32,
        replace: bool,
    );
    fn wasmer_gui_cocoa_scene_watch_fallback(
        scene: *mut c_void,
        context: *mut c_void,
        presented: extern "C" fn(*mut c_void),
        dispose: extern "C" fn(*mut c_void),
    );
    fn wasmer_gui_cocoa_scene_hide(scene: *mut c_void);
    fn wasmer_gui_cocoa_scene_destroy(scene: *mut c_void);
}

#[derive(Clone, Copy, Default)]
struct SceneRevision {
    generation: u64,
    revision: u64,
    viewport: (u32, u32, u32),
}

impl SceneRevision {
    fn accepts(&self, new: Self, base: u64, visible: bool) -> bool {
        if new.generation < self.generation
            || (new.generation == self.generation && new.revision <= self.revision)
        {
            return false;
        }
        base == 0
            || (visible
                && new.generation == self.generation
                && base == self.revision
                && new.viewport == self.viewport)
    }
}

struct Scene {
    raw: NonNull<c_void>,
    layers: HashMap<(u64, u64), Option<Arc<dyn RetainedMetalBacking>>>,
    revision: SceneRevision,
    fallback_epoch: u64,
}

// SAFETY: the scene is installed on the NSView owner thread. Every later
// mutation of the dedicated Core Animation subtree is serialized by a mutex.
unsafe impl Send for Scene {}

impl Scene {
    fn hide(&mut self) {
        if !self.layers.is_empty() {
            unsafe { wasmer_gui_cocoa_scene_hide(self.raw.as_ptr()) };
            self.layers.clear();
            self.invalidate_fallback();
        }
    }

    fn invalidate_fallback(&mut self) {
        self.fallback_epoch = self.fallback_epoch.wrapping_add(1);
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        unsafe { wasmer_gui_cocoa_scene_destroy(self.raw.as_ptr()) }
    }
}

pub(super) struct CocoaPresenter(Arc<Mutex<Scene>>);

impl CocoaPresenter {
    pub(super) unsafe fn attach(view: NonNull<c_void>) -> Option<Box<dyn RetainedMetalPresenter>> {
        let scene = unsafe { wasmer_gui_cocoa_scene_create(view.as_ptr()) };
        Some(Box::new(Self(Arc::new(Mutex::new(Scene {
            raw: NonNull::new(scene)?,
            layers: HashMap::new(),
            revision: SceneRevision::default(),
            fallback_epoch: 0,
        })))))
    }

    fn scene(&self) -> std::sync::MutexGuard<'_, Scene> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

struct Fallback {
    scene: std::sync::Weak<Mutex<Scene>>,
    epoch: u64,
}

extern "C" fn presented(context: *mut c_void) {
    // The drawable retains its context for the duration of the callback.
    let watch = unsafe { &*context.cast::<Fallback>() };
    if let Some(scene) = watch.scene.upgrade() {
        let mut scene = scene.lock().unwrap_or_else(|p| p.into_inner());
        if scene.fallback_epoch == watch.epoch {
            scene.hide();
        }
    }
}

extern "C" fn dispose(context: *mut c_void) {
    // The drawable owns this box even if it never gets presented.
    drop(unsafe { Box::from_raw(context.cast::<Fallback>()) });
}

// SAFETY: the live NSView and Dawn surface retain the installed CAMetalLayer.
// The presenter is owned by the surface, which also owns the WindowTarget.
unsafe impl RetainedMetalPresenter for CocoaPresenter {
    fn metal_layer(&self) -> Option<NonNull<c_void>> {
        NonNull::new(unsafe { wasmer_gui_cocoa_scene_metal_layer(self.scene().raw.as_ptr()) })
    }

    fn commit(&self, update: RetainedMetalTransaction) -> bool {
        let (width, height) = update.size;
        if width == 0
            || height == 0
            || update.generation == 0
            || update.revision <= update.base_revision
            || !(0.25..=8.0).contains(&update.scale)
            || update.layers.is_empty()
            || update.layers.len() > 4096
        {
            return false;
        }
        let replace = update.base_revision == 0;
        let revision = SceneRevision {
            generation: update.generation,
            revision: update.revision,
            viewport: (width, height, update.scale.to_bits()),
        };
        let mut scene = self.scene();
        if !scene
            .revision
            .accepts(revision, update.base_revision, !scene.layers.is_empty())
        {
            return false;
        }

        let mut layers = Vec::with_capacity(update.layers.len());
        let mut backings = HashMap::with_capacity(update.layers.len());
        for layer in update.layers {
            let key = (layer.node, layer.item);
            if backings.contains_key(&key) || (!replace && !scene.layers.contains_key(&key)) {
                return false;
            }
            let Some(raw) = CocoaLayer::validated(&layer) else {
                return false;
            };
            layers.push(raw);
            let backing = match layer.content {
                RetainedContent::Color(_) => None,
                RetainedContent::Texture { backing, .. } => Some(backing),
            };
            backings.insert(key, backing);
        }

        for backing in backings.values().flatten() {
            backing.publish();
        }
        let scale = f64::from(update.scale);
        unsafe {
            wasmer_gui_cocoa_scene_present(
                scene.raw.as_ptr(),
                layers.as_ptr(),
                layers.len(),
                f64::from(width) / scale,
                f64::from(height) / scale,
                update.scale,
                replace,
            )
        };
        scene.invalidate_fallback();
        if replace {
            scene.layers = backings;
        } else {
            scene.layers.extend(backings);
        }
        scene.revision = revision;
        true
    }

    fn watch_fallback(&self) {
        let scene = self.scene();
        if scene.layers.is_empty() {
            return;
        }
        let watch = Box::new(Fallback {
            scene: Arc::downgrade(&self.0),
            epoch: scene.fallback_epoch,
        });
        unsafe {
            wasmer_gui_cocoa_scene_watch_fallback(
                scene.raw.as_ptr(),
                Box::into_raw(watch).cast(),
                presented,
                dispose,
            )
        }
    }

    fn invalidate_fallback(&self) {
        self.scene().invalidate_fallback();
    }

    fn hide(&self) {
        self.scene().hide();
    }
}

#[cfg(test)]
mod tests {
    use super::{CocoaLayer, RetainedContent, RetainedLayer, SceneRevision};

    #[test]
    fn color_layer_requires_finite_geometry_and_normalized_color() {
        let mut layer = RetainedLayer {
            node: 1,
            item: 2,
            destination: [0.0, 0.0, 128.0, 64.0],
            clip: [0.0, 0.0, 128.0, 64.0],
            content: RetainedContent::Color([1.0, 0.0, 0.5, 1.0]),
        };
        let raw = CocoaLayer::validated(&layer).unwrap();
        assert_eq!(raw.kind, 0);
        assert!(raw.surface.is_null());
        assert_eq!(raw.color, [1.0, 0.0, 0.5, 1.0]);
        layer.destination[0] = f32::NAN;
        assert!(CocoaLayer::validated(&layer).is_none());
        layer.destination[0] = 0.0;
        layer.content = RetainedContent::Color([1.0, 0.0, 0.5, 1.01]);
        assert!(CocoaLayer::validated(&layer).is_none());
    }

    #[test]
    fn revision_requires_current_base_and_viewport_for_delta() {
        let revision = |generation, revision, viewport| SceneRevision {
            generation,
            revision,
            viewport,
        };
        let viewport = (640, 480, 1.0f32.to_bits());
        let current = revision(2, 4, viewport);
        assert!(current.accepts(revision(2, 5, viewport), 4, true));
        assert!(!current.accepts(revision(2, 5, viewport), 3, true));
        assert!(!current.accepts(revision(2, 5, viewport), 4, false));
        assert!(!current.accepts(revision(2, 5, (320, 240, viewport.2)), 4, true));
        assert!(!current.accepts(revision(2, 4, viewport), 0, true));
        assert!(!current.accepts(revision(1, 8, viewport), 0, true));
        assert!(!current.accepts(revision(3, 1, viewport), 4, true));
        assert!(current.accepts(revision(3, 1, viewport), 0, true));
    }
}
