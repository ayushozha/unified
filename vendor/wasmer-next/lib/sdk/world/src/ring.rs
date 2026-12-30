//! A fixed, shared WebAssembly queue. Store-local functions are the only
//! capabilities exported to clients. Guests never receive the backing memory.
use crate::Error;
use wasmer::{
    Function, Instance, Memory, MemoryType, Module, Pages, SharedMemory, Store, TypedFunction,
    imports,
};

// Kept in sync with ring.wat. Each cell has a sequence number and two data words.
const HEADER: usize = 128;
const SLOT: usize = 24;

fn state(error: impl std::fmt::Display) -> Error {
    Error::State(error.to_string())
}

/// Two opaque words with no reserved values or pointer interpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    pub data: u64,
}

/// One fixed shared Wasm page. Attach in each participating Store using
/// the same engine. Channel state is external to guest checkpoints.
#[derive(Clone)]
pub struct SharedRing {
    module: Module,
    buffer: SharedMemory,
}

impl SharedRing {
    /// Use a power of two from 2 through 2048, inclusive. The trusted
    /// transport must run to completion after it claims a queue position.
    pub fn new(store: &mut Store, capacity: usize) -> Result<Self, Error> {
        if !capacity.is_power_of_two()
            || !(2..=(Pages::ONE.bytes().0 - HEADER) / SLOT).contains(&capacity)
        {
            return Err(Error::Config("invalid shared ring capacity"));
        }
        let module = Module::new(&*store, include_bytes!("ring.wat")).map_err(state)?;
        let page = Pages::ONE;
        let ty = MemoryType::new(page, Some(page), true).map_err(state)?;
        let memory = Memory::new(store, ty).map_err(state)?;
        // No other store or guest can see the page during initialization.
        let view = memory.view(store);
        view.write(8, &(capacity as u64).to_le_bytes())
            .map_err(state)?;
        for index in 0..capacity {
            view.write(
                (HEADER + SLOT * index) as u64,
                &(index as u64).to_le_bytes(),
            )
            .map_err(state)?;
        }
        let buffer = memory
            .as_shared(store)
            .ok_or(Error::Unsupported("shared channel memory"))?;
        Ok(Self { module, buffer })
    }

    /// Populate a Store with a pair of typed accessors for this queue.
    pub fn attach(&self, store: &mut Store) -> Result<RingPort, Error> {
        let memory = self.buffer.clone().try_attach(store).map_err(state)?;
        let imports = imports! { "channel" => { "buffer" => memory } };
        let instance = Instance::new(store, &self.module, &imports).map_err(state)?;
        Ok(RingPort {
            push: instance
                .exports
                .get_typed_function(&*store, "push")
                .map_err(state)?,
            pop: instance
                .exports
                .get_typed_function(&*store, "pop")
                .map_err(state)?,
        })
    }
}

/// Endpoints belong to the attaching Store. Share a SharedRing between
/// threads and attach locally. A negative result can indicate contention.
pub struct RingPort {
    push: TypedFunction<(i64, i64), i32>,
    pop: TypedFunction<(), (i32, i64, i64)>,
}

impl RingPort {
    /// A guest can import this function without receiving read access.
    /// Returns 1 on enqueue, 0 on full or contention.
    pub fn sender(&self) -> &Function {
        self.push.as_function()
    }

    /// A receiver gets a success bit and two words. On failure the words are zero.
    pub fn receiver(&self) -> &Function {
        self.pop.as_function()
    }

    /// False leaves the original message with the caller. Never replaces a queued value.
    pub fn try_push(&self, store: &mut Store, message: Message) -> Result<bool, Error> {
        if !self.sender().is_from_store(store) {
            return Err(Error::Config("ring port belongs to a different store"));
        }
        let status = self
            .push
            .call(store, message.id as i64, message.data as i64)
            .map_err(state)?;
        Ok(status == 1)
    }

    /// None means empty, contended or waiting for publication. There is no internal retry.
    pub fn try_pop(&self, store: &mut Store) -> Result<Option<Message>, Error> {
        if !self.receiver().is_from_store(store) {
            return Err(Error::Config("ring port belongs to a different store"));
        }
        let (ready, id, data) = self.pop.call(store).map_err(state)?;
        Ok((ready == 1).then_some(Message {
            id: id as u64,
            data: data as u64,
        }))
    }
}

#[cfg(test)]
mod tests;
