use std::fmt;
use std::str::FromStr;

use crate::backend::nusb_usb::NusbDiscovery;
use crate::protocol::{gs_usb, jcan};
use crate::{
    CanBus, CanChannelConfig, CanModeFlags, DeviceDiscovery, DeviceMode, Result, XcanError,
};

/// A CAN source. USB serials are compared case-insensitively; interface names are exact.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Xcan(String),
    Jcan(String),
    SocketCan(String),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, address) = match self {
            Self::Xcan(serial) => ("xcan", serial),
            Self::Jcan(serial) => ("jcan", serial),
            Self::SocketCan(interface) => ("socketcan", interface),
        };
        write!(f, "{kind}:{address}")
    }
}

impl FromStr for Source {
    type Err = XcanError;

    fn from_str(value: &str) -> Result<Self> {
        match value.split_once(':') {
            Some((kind, address))
                if !address.is_empty() && !address.chars().any(char::is_whitespace) =>
            {
                match kind {
                    "xcan" => Ok(Self::Xcan(address.into())),
                    "jcan" => Ok(Self::Jcan(address.into())),
                    "socketcan" => Ok(Self::SocketCan(address.into())),
                    _ => Err(invalid_source()),
                }
            }
            _ => Err(invalid_source()),
        }
    }
}

fn invalid_source() -> XcanError {
    XcanError::InvalidArgument(
        "source must be xcan:SERIAL, jcan:SERIAL, or socketcan:INTERFACE".into(),
    )
}

impl Source {
    /// Interface token for a candump log. USB sources use stable names without exposing serials.
    pub fn log_interface(&self) -> &str {
        match self {
            Self::Xcan(_) => "xcan0",
            Self::Jcan(_) => "jcan0",
            Self::SocketCan(interface) => interface,
        }
    }
}

/// Enumerate selectable sources. This may perform USB I/O. Call off the UI thread.
/// An X-CAN bound to the Linux kernel can appear as both USB and `SocketCAN`.
pub fn list_sources() -> Result<Vec<Source>> {
    let discovery = NusbDiscovery;
    let mut sources = discovery
        .scan(&[DeviceMode::App])?
        .into_iter()
        .map(|device| Source::Xcan(device.serial))
        .collect::<Vec<_>>();
    sources.extend(discovery.scan_jcan()?.into_iter().map(Source::Jcan));
    #[cfg(target_os = "linux")]
    sources.extend(
        crate::backend::socketcan_bus::find_socketcan_interfaces()
            .into_iter()
            .map(Source::SocketCan),
    );
    sources.sort_unstable();
    Ok(sources)
}

pub(super) fn select_source(requested: Option<Source>) -> Result<Source> {
    if let Some(source) = requested {
        return Ok(source);
    }
    let sources = list_sources()?;
    let mut candidates = sources.iter().filter(|source| {
        #[cfg(target_os = "linux")]
        if let Source::SocketCan(interface) = source
            && let Some(serial) = crate::backend::socketcan_bus::usb_serial(interface)
        {
            return !sources.iter().any(
                |source| matches!(source, Source::Xcan(uid) if uid.eq_ignore_ascii_case(&serial)),
            );
        }
        let _ = source;
        true
    });
    match (candidates.next(), candidates.next()) {
        (None, _) => Err(XcanError::NotFound("no CAN sources found".into())),
        (Some(source), None) => Ok(source.clone()),
        _ => Err(XcanError::AmbiguousSource(
            sources
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", "),
        )),
    }
}

/// USB channel settings. `SocketCAN` uses the system's bitrate, sample points, FD,
/// listen-only and termination settings and ignores this entire struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbChannel {
    pub nominal_bitrate: u32,
    /// `Some` enables CAN FD. `None` selects classic CAN.
    pub data_bitrate: Option<u32>,
    /// Nominal sample point in permille (875 means 87.5%).
    pub sample_point: u16,
    /// Data sample point in permille, defaulting to the nominal sample point.
    pub data_sample_point: Option<u16>,
    pub listen_only: bool,
    /// Change the JCAN terminator only when explicitly requested.
    pub jcan_termination: Option<bool>,
}

impl Default for UsbChannel {
    fn default() -> Self {
        Self {
            nominal_bitrate: 500_000,
            data_bitrate: None,
            sample_point: 875,
            data_sample_point: None,
            listen_only: false,
            jcan_termination: None,
        }
    }
}

impl UsbChannel {
    /// Check the settings for a source without accessing the adapter or interface.
    pub fn validate_for(self, source: &Source) -> Result<()> {
        match source {
            Source::Xcan(_) => self.timing(true).map(|_| ()),
            Source::Jcan(_) => self.timing(false).map(|_| ()),
            Source::SocketCan(_) if cfg!(target_os = "linux") => Ok(()),
            Source::SocketCan(_) => Err(XcanError::Unsupported("SocketCAN requires Linux".into())),
        }
    }

    fn timing(self, xcan: bool) -> Result<CanChannelConfig> {
        let modes = CanModeFlags {
            fd: self.data_bitrate.is_some(),
            listen_only: self.listen_only,
            hw_timestamp: xcan,
            berr_reporting: true,
            ..CanModeFlags::default()
        };
        let channel_config = if xcan {
            gs_usb::xcan_channel_config
        } else {
            jcan::channel_config
        };
        let mut config = channel_config(
            self.nominal_bitrate,
            self.data_bitrate,
            self.sample_point,
            modes,
        )?;
        if let Some(sample) = self.data_sample_point {
            let bitrate = self.data_bitrate.ok_or_else(|| {
                XcanError::InvalidArgument("data sample point requires CAN FD".into())
            })?;
            let (clock, limits) = if xcan {
                (gs_usb::XCAN_FDCAN_CLOCK_HZ, &gs_usb::XCAN_DATA_LIMITS)
            } else {
                (jcan::CLOCK_HZ, &jcan::DATA_LIMITS)
            };
            config.data = Some(gs_usb::calculate_bit_timing(
                clock, bitrate, sample, limits,
            )?);
            if xcan {
                gs_usb::validate_fdcan_config(&config)?;
            } else {
                jcan::validate_config(&config)?;
            }
        }
        Ok(config)
    }

    pub(super) fn open(self, source: &Source) -> Result<Box<dyn CanBus>> {
        let discovery = NusbDiscovery;
        match source {
            Source::Xcan(serial) => {
                let config = self.timing(true)?;
                let control = discovery.open_control(serial, DeviceMode::App)?;
                let mut bus = discovery.open_can(serial, true, config)?;
                bus.verify_echoes(control);
                Ok(Box::new(bus))
            }
            Source::Jcan(serial) => {
                let config = self.timing(false)?;
                Ok(Box::new(NusbDiscovery::open_jcan_with_termination(
                    serial,
                    config,
                    self.jcan_termination,
                )?))
            }
            #[cfg(target_os = "linux")]
            Source::SocketCan(interface) => Ok(Box::new(
                crate::backend::socketcan_bus::SocketCanBus::open(interface)?,
            )),
            #[cfg(not(target_os = "linux"))]
            Source::SocketCan(_) => Err(XcanError::Unsupported("SocketCAN requires Linux".into())),
        }
    }
}
