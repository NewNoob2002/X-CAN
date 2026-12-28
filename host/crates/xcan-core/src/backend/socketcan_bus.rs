//! Linux `SocketCAN` backend for classic CAN and CAN-FD.

use std::fs;
use std::io;
use std::time::{Duration, Instant};

use socketcan::{
    CanAnyFrame, CanDataFrame, CanErrorFrame, CanFdFrame, CanFdSocket, CanRemoteFrame,
    EmbeddedFrame, ExtendedId, Frame, Id, Socket, SocketOptions, StandardId,
    id::{ERR_MASK_ALL, FdFlags},
};

use crate::error::{Result, XcanError};
use crate::transport::CanBus;
use crate::types::{CanFrame, FrameDirection};

/// A raw `SocketCAN` socket bound to a Linux CAN interface.
pub struct SocketCanBus {
    socket: Option<CanFdSocket>,
}

impl SocketCanBus {
    /// Open an interface with CAN-FD and error frame reception enabled.
    pub fn open(interface: &str) -> Result<Self> {
        let socket = CanFdSocket::open(interface)?;
        socket.set_error_filter_accept_all()?;
        Ok(Self {
            socket: Some(socket),
        })
    }

    fn socket(&self) -> io::Result<&CanFdSocket> {
        self.socket
            .as_ref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "SocketCAN bus is stopped"))
    }
}

impl CanBus for SocketCanBus {
    fn send(&mut self, frame: &CanFrame) -> Result<()> {
        self.socket()?.write_frame(&to_socketcan_frame(frame)?)?;
        Ok(())
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        let socket = self.socket()?;
        let start = Instant::now();
        loop {
            match socket.read_frame_timeout(timeout.saturating_sub(start.elapsed())) {
                Ok(frame) => return Ok(Some(from_socketcan_frame(&frame))),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    if start.elapsed() >= timeout {
                        return Ok(None);
                    }
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Ok(None);
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.socket = None;
        Ok(())
    }
}

/// Convert to the Linux wire representation. For RTR frames, `data.len()` carries the DLC.
/// The kernel representation pads error payloads to 8 bytes and FD payloads to a valid DLC size.
pub fn to_socketcan_frame(frame: &CanFrame) -> Result<CanAnyFrame> {
    if (!frame.fd && (frame.brs || frame.esi)) || (frame.fd && frame.rtr) {
        return Err(XcanError::InvalidArgument(
            "incompatible CAN frame flags".into(),
        ));
    }
    if frame.error {
        if frame.fd || frame.rtr || frame.extended || frame.id > ERR_MASK_ALL {
            return Err(XcanError::InvalidArgument(
                "invalid SocketCAN error frame flags or ID".into(),
            ));
        }
        return CanErrorFrame::new_error(frame.id, &frame.data)
            .map(CanAnyFrame::Error)
            .map_err(|error| XcanError::InvalidArgument(error.to_string()));
    }

    let id = if frame.extended {
        ExtendedId::new(frame.id).map(Id::Extended)
    } else {
        u16::try_from(frame.id)
            .ok()
            .and_then(StandardId::new)
            .map(Id::Standard)
    }
    .ok_or_else(|| XcanError::InvalidArgument(format!("invalid CAN ID {:#x}", frame.id)))?;
    let converted = if frame.fd {
        let mut flags = FdFlags::empty();
        flags.set(FdFlags::BRS, frame.brs);
        flags.set(FdFlags::ESI, frame.esi);
        CanFdFrame::with_flags(id, &frame.data, flags).map(CanAnyFrame::Fd)
    } else if frame.rtr {
        CanRemoteFrame::new_remote(id, frame.data.len()).map(CanAnyFrame::Remote)
    } else {
        CanDataFrame::new(id, &frame.data).map(CanAnyFrame::Normal)
    };
    converted.ok_or_else(|| {
        XcanError::InvalidArgument(format!("invalid CAN data length {}", frame.data.len()))
    })
}

/// Convert a Linux CAN frame. RTR frames use zero bytes solely to preserve the requested DLC.
pub fn from_socketcan_frame(frame: &CanAnyFrame) -> CanFrame {
    let (fd, brs, esi) = match frame {
        CanAnyFrame::Fd(frame) => (true, frame.is_brs(), frame.is_esi()),
        _ => (false, false, false),
    };
    let id = match frame {
        CanAnyFrame::Error(frame) => frame.error_bits(),
        _ => frame.raw_id(),
    };
    let error = matches!(frame, CanAnyFrame::Error(_));
    let rtr = frame.is_remote_frame();
    CanFrame {
        id,
        extended: frame.is_extended(),
        rtr,
        error,
        fd,
        brs,
        esi,
        overflow: false,
        direction: if error {
            FrameDirection::Error
        } else {
            FrameDirection::Rx
        },
        timestamp_us: None,
        data: if rtr {
            vec![0; frame.dlc()]
        } else {
            frame.data().to_vec()
        },
    }
}

/// Return sorted `can*` interface names bound to the Linux `gs_usb` driver.
pub fn find_xcan_socketcan_interfaces() -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    let mut interfaces = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.starts_with("can") {
                return None;
            }
            let driver = fs::read_link(entry.path().join("device/driver")).ok()?;
            (driver.file_name()? == "gs_usb").then_some(name)
        })
        .collect::<Vec<_>>();
    interfaces.sort_unstable();
    interfaces
}
