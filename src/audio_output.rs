//! Discovery and selection of the audio output device.
//!
//! `cpal` exposes a different device list on each platform (ALSA on Linux,
//! WASAPI on Windows, CoreAudio on macOS).  Devices are identified by their
//! name, plus an occurrence index to disambiguate the rare backends that
//! report several devices with the same name.

use cpal::traits::{DeviceTrait, HostTrait};

/// A stable, backend-agnostic way to designate an output device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OutputDeviceSelection {
    pub name: String,
    /// Zero-based occurrence among the devices sharing `name`.
    pub occurrence: usize,
}

/// One entry offered in the output-device menu.
#[derive(Clone, Debug)]
pub(crate) struct OutputDeviceInfo {
    pub selection: OutputDeviceSelection,
    pub is_default: bool,
}

impl OutputDeviceInfo {
    /// Human-readable label for menus and diagnostics.
    pub(crate) fn label(&self) -> String {
        if self.is_default {
            format!("{} (system default)", self.selection.name)
        } else {
            self.selection.name.clone()
        }
    }
}

/// Enumerates the output devices available on the default host.
///
/// The returned list is sorted by name (and occurrence) so the menu is stable
/// between refreshes.  On ALSA this call opens every PCM candidate, so it is
/// intended to be used when the menu is refreshed rather than on every frame.
pub(crate) fn list_output_devices() -> Vec<OutputDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|device| device.name().ok());

    let mut occurrences = std::collections::HashMap::<String, usize>::new();
    let mut devices = Vec::new();

    if let Ok(outputs) = host.output_devices() {
        for device in outputs {
            let Ok(name) = device.name() else {
                continue;
            };
            let occurrence = occurrences.entry(name.clone()).or_insert(0);
            let selection = OutputDeviceSelection {
                name,
                occurrence: *occurrence,
            };
            *occurrence += 1;
            let is_default = default_name.as_deref() == Some(selection.name.as_str())
                && selection.occurrence == 0;
            devices.push(OutputDeviceInfo {
                selection,
                is_default,
            });
        }
    }

    devices.sort_by(|left, right| {
        left.selection
            .name
            .to_lowercase()
            .cmp(&right.selection.name.to_lowercase())
            .then(left.selection.occurrence.cmp(&right.selection.occurrence))
    });
    devices
}

/// Resolves the selected device, falling back to the system default when the
/// requested device is missing (unplugged, renamed, backend changed, …).
pub(crate) fn resolve_output_device(
    selection: Option<&OutputDeviceSelection>,
) -> Option<cpal::Device> {
    let host = cpal::default_host();
    let Some(selection) = selection else {
        return host.default_output_device();
    };

    // Fast path: most users keep the system default, for which no enumeration
    // (and therefore no device opening) is necessary.
    if let Some(default) = host.default_output_device() {
        if default.name().ok().as_deref() == Some(selection.name.as_str())
            && selection.occurrence == 0
        {
            return Some(default);
        }
    }

    if let Ok(outputs) = host.output_devices() {
        let mut seen = 0usize;
        for device in outputs {
            if device.name().ok().as_deref() != Some(selection.name.as_str()) {
                continue;
            }
            if seen == selection.occurrence {
                return Some(device);
            }
            seen += 1;
        }
    }

    let fallback = host.default_output_device();
    if fallback.is_some() {
        eprintln!(
            "Selected audio output '{}' is unavailable; using the system default",
            selection.name
        );
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_info_labels_the_default() {
        let info = OutputDeviceInfo {
            selection: OutputDeviceSelection {
                name: "Speakers".to_string(),
                occurrence: 0,
            },
            is_default: true,
        };
        assert_eq!(info.label(), "Speakers (system default)");
    }

    #[test]
    fn device_info_labels_other_devices_plainly() {
        let info = OutputDeviceInfo {
            selection: OutputDeviceSelection {
                name: "HDMI".to_string(),
                occurrence: 0,
            },
            is_default: false,
        };
        assert_eq!(info.label(), "HDMI");
    }

    #[test]
    fn listing_does_not_panic() {
        // Device availability depends on the machine running the tests; the
        // only guaranteed property is that enumeration is safe.
        let _ = list_output_devices();
    }
}
