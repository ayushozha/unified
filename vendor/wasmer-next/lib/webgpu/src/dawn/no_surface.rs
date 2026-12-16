//! `WGPUSurface` without the `surfaces` feature: the embedder offers no
//! presentation targets, so no surface is ever created and every surface call
//! fails as it does for a handle that is not a live surface.

use std::sync::Arc;

use super::ffi::Kind;
use super::{Host, Native, log};
use crate::abi::enums::{Status, SurfaceGetCurrentTextureStatus};
use crate::abi::structs::{SurfaceConfiguration, SurfaceDescriptor, SurfaceTexture};
use crate::abi::{Cx, Handle, OutPtr};

/// No surface exists in this build.
pub(crate) enum SurfaceState {}

impl SurfaceState {
    #[allow(dead_code)]
    pub(super) fn of(_object: &Native) -> Option<&Arc<SurfaceState>> {
        None
    }
}

impl Host {
    pub(crate) fn manual_instance_create_surface(
        &self,
        _cx: &mut Cx<'_>,
        instance: Handle,
        _descriptor: &SurfaceDescriptor,
    ) -> Handle {
        if self.object(instance, Kind::Instance).is_some() {
            log(|| {
                "wgpuInstanceCreateSurface: this build has no surfaces (the `surfaces` feature)"
                    .to_owned()
            });
        }
        0
    }

    pub(crate) fn surface_capabilities(
        &self,
        _surface: Handle,
        _adapter: Handle,
    ) -> Option<Vec<u8>> {
        None
    }

    pub(crate) fn manual_surface_configure(
        &self,
        _cx: &mut Cx<'_>,
        _surface: Handle,
        _config: &SurfaceConfiguration,
    ) {
    }

    pub(crate) fn manual_surface_get_current_texture(
        &self,
        cx: &mut Cx<'_>,
        _surface: Handle,
        surface_texture: OutPtr<SurfaceTexture>,
    ) {
        if surface_texture.is_null() {
            return;
        }
        let result = SurfaceTexture {
            chain: Default::default(),
            texture: 0,
            status: SurfaceGetCurrentTextureStatus::Error,
        };
        let _ = surface_texture.write(&cx.mem, &result);
    }

    pub(crate) fn manual_surface_present(&self, _cx: &mut Cx<'_>, _surface: Handle) -> Status {
        Status::Error
    }

    pub(crate) fn manual_surface_unconfigure(&self, _cx: &mut Cx<'_>, _surface: Handle) {}

    pub(crate) fn manual_surface_set_label(
        &self,
        _cx: &mut Cx<'_>,
        _surface: Handle,
        _label: &str,
    ) {
    }

    pub(crate) fn manual_surface_wasix_get_size(
        &self,
        _cx: &mut Cx<'_>,
        _surface: Handle,
        _width: u32,
        _height: u32,
    ) -> Status {
        Status::Error
    }
}
