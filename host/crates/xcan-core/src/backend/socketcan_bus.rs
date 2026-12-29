//! Linux `SocketCAN` backend for classic CAN and CAN-FD.

use std::ffi::CStr;
use std::fs;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::ptr;
use std::time::{Duration, Instant};

use neli::{
    consts::{
        nl::NlmF,
        rtnl::{Iff, Ifla, IflaInfo, RtAddrFamily, Rtm},
        socket::NlFamily,
    },
    nl::{NlPayload, Nlmsghdr, NlmsghdrBuilder},
    rtnl::{Ifinfomsg, IfinfomsgBuilder, Rtattr},
    socket::synchronous::NlSocketHandle,
    utils::Groups,
};
use socketcan::{
    CanAddr, CanAnyFrame, CanDataFrame, CanErrorFrame, CanFdFrame, CanFdSocket, CanInterface,
    CanRemoteFrame, EmbeddedFrame, ExtendedId, Frame, Id, Socket, SocketOptions, StandardId,
    id::{ERR_MASK_ALL, FdFlags},
};

use crate::error::{Result, XcanError};
use crate::transport::CanBus;
use crate::types::{BusStatus, CanFrame, CanState, FrameDirection};

/// A raw `SocketCAN` socket bound to a Linux CAN interface.
pub struct SocketCanBus {
    socket: Option<CanFdSocket>,
    interface: CanInterface,
    index: u32,
    gs_usb: bool,
    kernel_drops: u32,
    dropped: u64,
}

impl SocketCanBus {
    /// Open an interface with CAN-FD and error frame reception enabled.
    pub fn open(interface: &str) -> Result<Self> {
        let address = CanAddr::from_iface(interface)?;
        let index = address.ifindex();
        let socket = CanFdSocket::open_addr(&address)?;
        socket.set_error_filter_accept_all()?;
        socket.set_socket_option_int(libc::SOL_SOCKET, libc::SO_RXQ_OVFL, 1)?;
        socket.set_write_timeout(Duration::from_millis(10))?;
        let gs_usb = is_gs_usb(interface);
        Ok(Self {
            socket: Some(socket),
            interface: CanInterface::open_iface(index),
            index,
            gs_usb,
            kernel_drops: 0,
            dropped: 0,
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
        self.socket()?
            .write_frame(&to_socketcan_frame(frame)?)
            .map_err(map_socket_error)?;
        Ok(())
    }

    fn try_send(&mut self, frame: &CanFrame) -> Result<bool> {
        match self.send(frame) {
            Ok(()) => Ok(true),
            Err(XcanError::Io(error))
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.raw_os_error() == Some(libc::ENOBUFS) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<CanFrame>> {
        let fd = self.socket()?.as_raw_fd();
        let start = Instant::now();
        loop {
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let wait = timeout.saturating_sub(start.elapsed());
            let millis = i32::try_from(wait.as_micros().div_ceil(1_000)).unwrap_or(i32::MAX);
            // `poll` only borrows this initialized descriptor for the call.
            match unsafe { libc::poll(&raw mut poll, 1, millis) } {
                0 => return Ok(None),
                -1 => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(map_socket_error(error));
                    }
                }
                _ => match receive(fd) {
                    Ok((mut frame, own, drops)) => {
                        if let Some(total) = drops {
                            self.dropped += u64::from(total.wrapping_sub(self.kernel_drops));
                            self.kernel_drops = total;
                        }
                        if own && !frame.error {
                            frame.direction = FrameDirection::TxEcho;
                        }
                        return Ok(Some(frame));
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                        ) => {}
                    Err(error) => return Err(map_socket_error(error)),
                },
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }

    fn stop(&mut self) -> Result<()> {
        self.socket = None;
        Ok(())
    }

    fn restart(&mut self) -> Result<()> {
        if self.gs_usb {
            self.interface.bring_down().map_err(io::Error::other)?;
            self.interface.bring_up().map_err(io::Error::other)?;
        } else {
            self.interface.restart().map_err(io::Error::other)?;
        }
        // Discard queued frames and confirmations from before the restart.
        let socket = self.socket()?;
        let replacement = CanFdSocket::open_iface(self.index)?;
        replacement.set_error_filter_accept_all()?;
        replacement.set_socket_option_int(libc::SOL_SOCKET, libc::SO_RXQ_OVFL, 1)?;
        replacement.set_write_timeout(Duration::from_millis(10))?;
        replacement.set_recv_own_msgs(socket.recv_own_msgs()?)?;
        self.socket = Some(replacement);
        self.kernel_drops = 0;
        Ok(())
    }

    fn status(&mut self) -> Result<BusStatus> {
        use socketcan::nl::CanState as LinuxState;
        let can = self.interface.can_params().map_err(io::Error::other)?;
        Ok(BusStatus {
            state: can.state.map(|state| match state {
                LinuxState::ErrorActive => CanState::ErrorActive,
                LinuxState::ErrorWarning => CanState::ErrorWarning,
                LinuxState::ErrorPassive => CanState::ErrorPassive,
                LinuxState::BusOff => CanState::BusOff,
                LinuxState::Stopped | LinuxState::Sleeping => CanState::Stopped,
            }),
            tx_errors: can.berr_counter.as_ref().map(|c| u32::from(c.txerr)),
            rx_errors: can.berr_counter.as_ref().map(|c| u32::from(c.rxerr)),
            ..BusStatus::default()
        })
    }

    fn receive_drops(&self) -> u64 {
        self.dropped
    }

    fn require_tx_confirmation(&mut self) -> Result<()> {
        require_kernel_confirmation(self.index)?;
        self.socket()?.set_recv_own_msgs(true)?;
        Ok(())
    }
}

fn require_kernel_confirmation(index: u32) -> Result<()> {
    let socket = NlSocketHandle::connect(NlFamily::Route, None, Groups::empty())
        .map_err(io::Error::other)?;
    let request = IfinfomsgBuilder::default()
        .ifi_family(RtAddrFamily::Unspecified)
        .ifi_index(index.cast_signed())
        .build()
        .map_err(io::Error::other)?;
    let message = NlmsghdrBuilder::default()
        .nl_type(Rtm::Getlink)
        .nl_flags(NlmF::REQUEST)
        .nl_payload(NlPayload::Payload(request))
        .build()
        .map_err(io::Error::other)?;
    socket.send(&message).map_err(io::Error::other)?;
    let reply = socket
        .recv::<Rtm, Ifinfomsg>()
        .map_err(io::Error::other)?
        .0
        .next()
        .transpose()
        .map_err(io::Error::other)?;
    match reply.as_ref().map(Nlmsghdr::nl_payload) {
        Some(NlPayload::Payload(link)) => check_tx_confirmation(link),
        Some(NlPayload::Err(error)) => Err(map_socket_error(io::Error::from_raw_os_error(
            -error.error(),
        ))),
        _ => Err(XcanError::Protocol(
            "missing SocketCAN link information".into(),
        )),
    }
}

fn check_tx_confirmation(link: &Ifinfomsg) -> Result<()> {
    let attrs = link.rtattrs().get_attr_handle();
    let info = attrs
        .get_attribute(Ifla::Linkinfo)
        .map(Rtattr::get_attr_handle::<IflaInfo>)
        .transpose()
        .map_err(io::Error::other)?;
    let virtual_can = info
        .as_ref()
        .and_then(|info| info.get_attribute(IflaInfo::Kind))
        .and_then(|kind| CStr::from_bytes_until_nul(kind.rta_payload().as_ref()).ok())
        .is_some_and(|kind| matches!(kind.to_bytes(), b"vcan" | b"vxcan"));
    // IFF_ECHO disables the CAN core's software fallback. Virtual links have no physical bus.
    if !virtual_can && !link.ifi_flags().contains(Iff::ECHO) {
        return Err(XcanError::TxConfirmationUnavailable);
    }
    if let Some(data) = info
        .as_ref()
        .and_then(|info| info.get_attribute(IflaInfo::Data))
    {
        let can = data.get_attr_handle::<u16>().map_err(io::Error::other)?;
        if let Some(mode) = can.get_attribute(libc::IFLA_CAN_CTRLMODE as u16) {
            // The UAPI can_ctrlmode contains two native-endian u32s, mask then flags.
            let flags = mode
                .rta_payload()
                .as_ref()
                .get(4..8)
                .and_then(|flags| flags.try_into().ok())
                .map(u32::from_ne_bytes)
                .ok_or_else(|| XcanError::Protocol("invalid SocketCAN control mode".into()))?;
            let unsuitable = libc::CAN_CTRLMODE_ONE_SHOT
                | libc::CAN_CTRLMODE_LOOPBACK
                | libc::CAN_CTRLMODE_LISTENONLY;
            if flags & unsuitable != 0 {
                return Err(XcanError::TxConfirmationUnavailable);
            }
        }
    }
    Ok(())
}

fn map_socket_error(error: io::Error) -> XcanError {
    if matches!(error.raw_os_error(), Some(libc::ENODEV | libc::ENXIO)) {
        XcanError::Disconnected {
            operation: "accessing the SocketCAN interface".into(),
        }
    } else {
        error.into()
    }
}

fn receive(fd: RawFd) -> io::Result<(CanFrame, bool, Option<u32>)> {
    // Linux CAN frame headers share their layout. recvmsg writes one whole frame.
    // The ancillary buffer is aligned for cmsghdr and has room for SO_RXQ_OVFL.
    unsafe {
        let mut wire: libc::canfd_frame = std::mem::zeroed();
        let mut ancillary = [0usize; 8];
        let mut iov = libc::iovec {
            iov_base: (&raw mut wire).cast(),
            iov_len: size_of_val(&wire),
        };
        let mut message: libc::msghdr = std::mem::zeroed();
        message.msg_iov = &raw mut iov;
        message.msg_iovlen = 1;
        message.msg_control = ancillary.as_mut_ptr().cast();
        message.msg_controllen = size_of_val(&ancillary);
        let len = libc::recvmsg(fd, &raw mut message, libc::MSG_DONTWAIT | libc::MSG_TRUNC);
        let frame = match usize::try_from(len) {
            Err(_) => return Err(io::Error::last_os_error()),
            Ok(libc::CAN_MTU) => CanAnyFrame::from(ptr::read_unaligned(
                (&raw const wire).cast::<libc::can_frame>(),
            )),
            Ok(libc::CANFD_MTU) => CanAnyFrame::from(wire),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected SocketCAN frame size",
                ));
            }
        };
        let mut drops = None;
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const message);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET
                && (*cmsg).cmsg_type == libc::SO_RXQ_OVFL
                && (*cmsg).cmsg_len >= libc::CMSG_LEN(4) as usize
            {
                drops = Some(ptr::read_unaligned(libc::CMSG_DATA(cmsg).cast::<u32>()));
                break;
            }
            cmsg = libc::CMSG_NXTHDR(&raw const message, cmsg);
        }
        Ok((
            from_socketcan_frame(&frame),
            message.msg_flags & libc::MSG_CONFIRM != 0,
            drops,
        ))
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

fn is_gs_usb(interface: &str) -> bool {
    fs::read_link(format!("/sys/class/net/{interface}/device/driver"))
        .is_ok_and(|path| path.file_name().is_some_and(|name| name == "gs_usb"))
}

pub(crate) fn usb_serial(interface: &str) -> Option<String> {
    if !is_gs_usb(interface) {
        return None;
    }
    let device = fs::canonicalize(format!("/sys/class/net/{interface}/device")).ok()?;
    let serial = fs::read_to_string(device.parent()?.join("serial")).ok()?;
    Some(serial.trim().into())
}

/// List all classic/FD `SocketCAN` interfaces (including virtual interfaces).
pub fn find_socketcan_interfaces() -> Vec<String> {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    let mut interfaces = entries
        .flatten()
        .filter_map(|entry| {
            let kind = fs::read_to_string(entry.path().join("type")).ok()?;
            (kind.trim() == "280")
                .then(|| entry.file_name().into_string().ok())
                .flatten()
        })
        .collect::<Vec<_>>();
    interfaces.sort_unstable();
    interfaces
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

#[cfg(test)]
mod tests {
    use super::*;
    use neli::{
        rtnl::RtattrBuilder,
        types::{Buffer, RtBuffer},
    };

    fn link(kind: &str, flags: Iff, mode: Option<u32>) -> Ifinfomsg {
        let mut info = RtattrBuilder::default()
            .rta_type(Ifla::Linkinfo)
            .rta_payload(Buffer::new())
            .build()
            .unwrap()
            .nest(
                &RtattrBuilder::default()
                    .rta_type(IflaInfo::Kind)
                    .rta_payload(kind)
                    .build()
                    .unwrap(),
            )
            .unwrap();
        if let Some(mode_flags) = mode {
            let mode = [0u32.to_ne_bytes(), mode_flags.to_ne_bytes()].concat();
            let data = RtattrBuilder::default()
                .rta_type(IflaInfo::Data)
                .rta_payload(Buffer::new())
                .build()
                .unwrap()
                .nest(
                    &RtattrBuilder::default()
                        .rta_type(libc::IFLA_CAN_CTRLMODE as u16)
                        .rta_payload(Buffer::from(mode))
                        .build()
                        .unwrap(),
                )
                .unwrap();
            info = info.nest(&data).unwrap();
        }
        let mut attrs = RtBuffer::new();
        attrs.push(info);
        IfinfomsgBuilder::default()
            .ifi_family(RtAddrFamily::Unspecified)
            .ifi_flags(flags)
            .rtattrs(attrs)
            .build()
            .unwrap()
    }

    #[test]
    fn accepts_driver_echo_or_known_virtual_link_and_rejects_fallback_on_physical_link() {
        assert!(check_tx_confirmation(&link("can", Iff::ECHO, Some(0))).is_ok());
        for kind in ["vcan", "vxcan"] {
            assert!(check_tx_confirmation(&link(kind, Iff::empty(), None)).is_ok());
        }
        for kind in ["can", "vcan-bridge"] {
            assert!(matches!(
                check_tx_confirmation(&link(kind, Iff::empty(), Some(0))),
                Err(XcanError::TxConfirmationUnavailable)
            ));
        }
    }

    #[test]
    fn refuses_restricted_controller_modes_even_with_driver_echo() {
        for mode in [
            libc::CAN_CTRLMODE_ONE_SHOT,
            libc::CAN_CTRLMODE_LOOPBACK,
            libc::CAN_CTRLMODE_LISTENONLY,
        ] {
            assert!(matches!(
                check_tx_confirmation(&link("can", Iff::ECHO, Some(mode))),
                Err(XcanError::TxConfirmationUnavailable)
            ));
        }
    }
}
