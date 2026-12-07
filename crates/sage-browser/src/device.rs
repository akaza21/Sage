use serde::{Deserialize, Serialize};

pub(crate) use crate::error::DeviceAdmitError;
#[cfg(any(windows, test, unix))]
pub(crate) mod emulation;
pub(crate) use emulation::Left;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use emulation::apply_with;

pub const RESPONSIVE: &str = "responsive";
const MIN_SIDE: u32 = 50;
const MAX_SIDE: u32 = 3840;
const MIN_SCALE_PERCENT: u16 = 10;
const MAX_SCALE_PERCENT: u16 = 100;

#[cfg(not(windows))]
pub const UNAVAILABLE_REASON: Option<&str> = Some("Device toolbar is unavailable on this platform");
#[cfg(windows)]
pub const UNAVAILABLE_REASON: Option<&str> = None;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Agent {
    Engine,
    Apple { device: &'static str },
    Android { model: &'static str },
}

#[derive(Debug, PartialEq)]
pub(crate) struct DevicePreset {
    pub id: &'static str,
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub(crate) scale_factor: f64,
    pub(crate) mobile: bool,
    pub(crate) agent: Agent,
}

pub(crate) const PRESETS: &[DevicePreset] = &[
    DevicePreset {
        id: RESPONSIVE,
        label: "Responsive",
        width: 0,
        height: 0,
        scale_factor: 0.0,
        mobile: false,
        agent: Agent::Engine,
    },
    DevicePreset {
        id: "iphone-se",
        label: "iPhone SE",
        width: 375,
        height: 667,
        scale_factor: 2.0,
        mobile: true,
        agent: Agent::Apple { device: "iPhone" },
    },
    DevicePreset {
        id: "iphone-14-pro-max",
        label: "iPhone 14 Pro Max",
        width: 430,
        height: 932,
        scale_factor: 3.0,
        mobile: true,
        agent: Agent::Apple { device: "iPhone" },
    },
    DevicePreset {
        id: "pixel-7",
        label: "Pixel 7",
        width: 412,
        height: 915,
        scale_factor: 2.625,
        mobile: true,
        agent: Agent::Android { model: "Pixel 7" },
    },
    DevicePreset {
        id: "galaxy-s20-ultra",
        label: "Samsung Galaxy S20 Ultra",
        width: 412,
        height: 915,
        scale_factor: 3.5,
        mobile: true,
        agent: Agent::Android { model: "SM-G988B" },
    },
    DevicePreset {
        id: "ipad-mini",
        label: "iPad Mini",
        width: 768,
        height: 1024,
        scale_factor: 2.0,
        mobile: true,
        agent: Agent::Apple { device: "iPad" },
    },
    DevicePreset {
        id: "ipad-air",
        label: "iPad Air",
        width: 820,
        height: 1180,
        scale_factor: 2.0,
        mobile: true,
        agent: Agent::Apple { device: "iPad" },
    },
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceRequest {
    pub preset: String,
    pub width: u32,
    pub height: u32,
    pub scale_percent: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceEmulation {
    #[serde(serialize_with = "preset_id")]
    pub(crate) preset: &'static DevicePreset,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) scale_percent: u16,
}

fn preset_id<S: serde::Serializer>(preset: &&DevicePreset, out: S) -> Result<S::Ok, S::Error> {
    out.serialize_str(preset.id)
}

pub fn admit(request: &DeviceRequest) -> Result<DeviceEmulation, DeviceAdmitError> {
    let preset = PRESETS
        .iter()
        .find(|preset| preset.id == request.preset)
        .ok_or(DeviceAdmitError::UnknownPreset)?;
    let (width, height) = (request.width, request.height);
    let fits = if preset.id == RESPONSIVE {
        [width, height]
            .iter()
            .all(|side| (MIN_SIDE..=MAX_SIDE).contains(side))
    } else {
        (width, height) == (preset.width, preset.height)
            || (width, height) == (preset.height, preset.width)
    };
    if !fits {
        return Err(DeviceAdmitError::InvalidSize {
            min: MIN_SIDE,
            max: MAX_SIDE,
        });
    }
    if !(MIN_SCALE_PERCENT..=MAX_SCALE_PERCENT).contains(&request.scale_percent) {
        return Err(DeviceAdmitError::InvalidScale);
    }
    Ok(DeviceEmulation {
        preset,
        width,
        height,
        scale_percent: request.scale_percent,
    })
}

pub fn unavailable_reason() -> Option<&'static str> {
    UNAVAILABLE_REASON
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "state", content = "device", rename_all = "camelCase")]
pub enum DeviceHeld {
    Known(Option<DeviceEmulation>),
    Unconfirmed,
}

impl Default for DeviceHeld {
    fn default() -> Self {
        Self::Known(None)
    }
}

impl DeviceHeld {
    pub fn confirmed(self) -> Option<DeviceEmulation> {
        match self {
            Self::Known(device) => device,
            Self::Unconfirmed => None,
        }
    }

    pub fn is_unconfirmed(self) -> bool {
        self == Self::Unconfirmed
    }
}

#[derive(Default)]
pub struct TabDevice {
    held: DeviceHeld,
    requests: u64,
}

impl TabDevice {
    pub fn held(&self) -> DeviceHeld {
        self.held
    }

    pub fn begin_request(&mut self) -> u64 {
        self.requests = self.requests.wrapping_add(1);
        self.requests
    }

    pub fn is_latest(&self, request: u64) -> bool {
        self.requests == request
    }

    pub fn settle(&mut self, request: u64, held: DeviceHeld) -> bool {
        if self.requests == request {
            self.held = held;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct DeviceFailure {
    message: String,
    held: DeviceHeld,
}

impl DeviceFailure {
    pub fn new(message: impl Into<String>, held: DeviceHeld) -> Self {
        Self {
            message: message.into(),
            held,
        }
    }

    pub fn held(&self) -> DeviceHeld {
        self.held
    }
}

pub fn held_after(
    requested: Option<DeviceEmulation>,
    applied: Result<(), (String, Left)>,
) -> Result<DeviceHeld, DeviceFailure> {
    match applied {
        Ok(()) => Ok(DeviceHeld::Known(requested)),
        Err((message, Left::Reset)) => Err(DeviceFailure::new(message, DeviceHeld::Known(None))),
        Err((message, Left::Unknown)) => Err(DeviceFailure::new(message, DeviceHeld::Unconfirmed)),
    }
}

#[cfg(test)]
mod tests;
