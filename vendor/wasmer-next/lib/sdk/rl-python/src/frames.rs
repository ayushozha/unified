//! Checked descriptions of observation frames inside a snapshot.

use crate::{Pool, Snapshot};
use pyo3::{
    exceptions::PyValueError,
    prelude::*,
    types::{PyDict, PyTuple},
};
use wlk_observation_frames::{AudioLayout, Colour, Content, Frame, ImageLayout};

/// Validate the frame at an address and describe it. Bytes stay in the snapshot.
#[pyfunction]
pub fn describe_frame<'py>(
    py: Python<'py>,
    snapshot: &Snapshot,
    address: i64,
    verify: bool,
) -> PyResult<Bound<'py, PyDict>> {
    // Observations are signed. Guest addresses above 2 GiB arrive negative.
    let address = i32::try_from(address)
        .map(|n| n as u32)
        .or_else(|_| u32::try_from(address))
        .map_err(|_| PyValueError::new_err("frame address must fit 32 bits"))?;
    let frame = Frame::read(snapshot.0.memory(), address)
        .and_then(|frame| {
            if verify {
                py.detach(|| frame.verify())?;
            }
            Ok(frame)
        })
        .map_err(|e| PyValueError::new_err(e.to_string()))?;
    let header = frame.header();
    let (kind, layout, colour, sample_rate) = match header.content() {
        Content::Image { layout, colour } => {
            let layout = match layout {
                ImageLayout::Hwc => "HWC",
                ImageLayout::Chw => "CHW",
            };
            let colour = match colour {
                Colour::Unspecified => None,
                Colour::Grey => Some("grey"),
                Colour::Rgb => Some("RGB"),
                Colour::Rgba => Some("RGBA"),
                Colour::Bgra => Some("BGRA"),
            };
            ("image", Some(layout), colour, None)
        }
        Content::Png => ("png", None, None, None),
        Content::Audio {
            layout,
            sample_rate,
        } => {
            let layout = match layout {
                AudioLayout::Interleaved => "interleaved",
                AudioLayout::Planar => "planar",
            };
            ("audio", Some(layout), None, Some(sample_rate))
        }
        Content::Tensor => ("tensor", None, None, None),
    };
    let size = header.dtype().size();
    let out = PyDict::new(py);
    out.set_item("kind", kind)?;
    out.set_item("layout", layout)?;
    out.set_item("colour", colour)?;
    out.set_item("sample_rate", sample_rate)?;
    out.set_item("sequence", header.sequence)?;
    out.set_item("timestamp_ns", header.timestamp_ns)?;
    out.set_item("dtype", header.dtype().numpy())?;
    out.set_item("shape", PyTuple::new(py, header.shape())?)?;
    out.set_item(
        "strides",
        PyTuple::new(py, header.strides().iter().map(|n| n * size))?,
    )?;
    out.set_item("offset", header.payload_offset())?;
    Ok(out)
}

/// Handles to every lane's committed state, in input order.
#[pyfunction]
pub fn pool_snapshots(pool: &Pool) -> Vec<Snapshot> {
    pool.0.snapshots().into_iter().map(Snapshot).collect()
}
