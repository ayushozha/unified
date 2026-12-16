//! A nonblocking barrier for a fixed group of environments and their switch.
//! Route all guest steps, timers and direct-client activity through [`Fleet::with`].
//! A checkpoint is process-local and restores only the state the embedder supplies.
//! No guest ABI, filesystem persistence or execution engine is required.

use std::{
    mem,
    sync::{Arc, Mutex, RwLock, TryLockError, Weak},
};
use wlk_abi::Errno;
use wlk_vnet_switch::{Switch, SwitchCheckpoint};

/// A paused environment. Keep immutable handles and original open endpoints
/// outside `State`. Include *all* reversible data, such as guest memory, globals,
/// virtual clocks and the filesystem overlay. Each fork must have independent
/// writable state and leave its input untouched, even on error.
pub trait Environment {
    type State;
    type Error;

    /// Return the same logical slot throughout the group's lifetime.
    fn state(&mut self) -> &mut Self::State;

    /// A fallible deep copy or copy-on-write fork. Do not run guest code here.
    fn fork(state: &Self::State) -> Result<Self::State, Self::Error>;
}

/// A busy group can be retried at the next safe point. A poisoned one must
/// be discarded. Network errors include insufficient space and stale endpoints.
#[derive(Debug, PartialEq, Eq)]
pub enum Error<E> {
    Empty,
    UnknownMember(usize),
    Foreign,
    Busy,
    Poisoned,
    Network(Errno),
    Member { index: usize, error: E },
}

fn lock_error<T, E>(err: TryLockError<T>) -> Error<E> {
    match err {
        TryLockError::WouldBlock => Error::Busy,
        TryLockError::Poisoned(_) => Error::Poisoned,
    }
}

/// The opaque owner identity prevents accidental cross-group restores, even
/// when two groups share the same switch and member count.
pub struct Checkpoint<M: Environment> {
    owner: Weak<()>,
    states: Vec<M::State>,
    network: SwitchCheckpoint,
}

impl<M: Environment> Checkpoint<M> {
    pub fn queued_bytes(&self) -> usize {
        self.network.charged_bytes()
    }
}

/// Members may run concurrently. A single writer closes admission for the
/// entire duration of capture or restore, without waiting on a blocked guest.
pub struct Fleet<M: Environment> {
    id: Arc<()>,
    switch: Arc<Switch>,
    members: RwLock<Vec<Mutex<M>>>,
}

impl<M: Environment> Fleet<M> {
    /// Give the group exclusive use of this switch and stable membership.
    pub fn new(switch: Arc<Switch>, members: Vec<M>) -> Result<Self, Error<M::Error>> {
        if members.is_empty() {
            return Err(Error::Empty);
        }
        Ok(Self {
            id: Arc::new(()),
            switch,
            members: RwLock::new(members.into_iter().map(Mutex::new).collect()),
        })
    }

    /// Execute one complete step. Do not return outstanding I/O, callbacks
    /// or futures that can still change the machine or the switch.
    pub fn with<T>(
        &self,
        index: usize,
        step: impl FnOnce(&mut M) -> T,
    ) -> Result<T, Error<M::Error>> {
        let members = self.members.try_read().map_err(lock_error)?;
        let mut member = members
            .get(index)
            .ok_or(Error::UnknownMember(index))?
            .try_lock()
            .map_err(lock_error)?;
        Ok(step(&mut member))
    }

    /// The byte ceiling covers queued network data. Member-level memory
    /// quotas belong to the environment's fork implementation.
    pub fn checkpoint(&self, queue_limit: usize) -> Result<Checkpoint<M>, Error<M::Error>> {
        let mut members = self.members.try_write().map_err(lock_error)?;
        let network = self
            .switch
            .checkpoint(queue_limit)
            .map_err(Error::Network)?;
        let states = members
            .iter_mut()
            .enumerate()
            .map(|(index, lock)| {
                let machine = lock.get_mut().map_err(|_| Error::Poisoned)?;
                M::fork(machine.state()).map_err(|error| Error::Member { index, error })
            })
            .collect::<Result<_, _>>()?;
        Ok(Checkpoint {
            owner: Arc::downgrade(&self.id),
            states,
            network,
        })
    }

    /// Stage every fork before network preflight. A rejected operation leaves
    /// every live machine and queue untouched. The image remains reusable.
    pub fn restore(&self, image: &Checkpoint<M>) -> Result<(), Error<M::Error>> {
        if !image.owner.ptr_eq(&Arc::downgrade(&self.id)) {
            return Err(Error::Foreign);
        }
        let mut members = self.members.try_write().map_err(lock_error)?;
        let mut staged = image
            .states
            .iter()
            .enumerate()
            .map(|(index, state)| M::fork(state).map_err(|error| Error::Member { index, error }))
            .collect::<Result<Vec<_>, _>>()?;
        let targets = members
            .iter_mut()
            .map(|lock| {
                let m = lock.get_mut().map_err(|_| Error::Poisoned)?;
                Ok(m.state())
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.switch
            .restore_with(&image.network, || {
                for (target, replacement) in targets.into_iter().zip(&mut staged) {
                    mem::swap(target, replacement);
                }
            })
            .map_err(Error::Network)?;
        drop(members);
        drop(staged);
        Ok(())
    }
}
