//! OS-Level Virtual Display Configuration for MikeTheTech's Virtual Display Driver (MttVDD).
//!
//! QuadDesk intentionally avoids writing a custom kernel display driver. Instead, the Windows 11
//! host relies on MttVDD configured with 3–4 virtual monitors (1920x1080 or 2560x1440 @ 60 Hz,
//! SDR 8-bit or HDR 10-bit), which Windows exposes as standard `IDXGIOutput` monitors.

use std::path::Path;

use quad_desk_protocol::ColorDepth;

use crate::error::HostError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MttVddConfig {
    /// Recommended: 3 or 4 virtual displays.
    pub monitor_count: u8,
    /// e.g. 1920 or 2560.
    pub width: u32,
    /// e.g. 1080 or 1440.
    pub height: u32,
    /// Locked 60 Hz for smooth media & low power.
    pub refresh_hz: u16,
    /// SDR 8-bit or HDR 10-bit.
    pub color_depth: ColorDepth,
    /// Optional explicit GPU friendly name for MttVDD adapter binding.
    pub gpu_friendly_name: Option<String>,
}

impl Default for MttVddConfig {
    fn default() -> Self {
        Self {
            monitor_count: 3,
            width: 2560,
            height: 1440,
            refresh_hz: 60,
            color_depth: ColorDepth::Sdr8Bit,
            gpu_friendly_name: None,
        }
    }
}

impl MttVddConfig {
    pub fn validate(&self) -> Result<(), HostError> {
        if !(1..=4).contains(&self.monitor_count) {
            return Err(HostError::InvalidConfig(format!(
                "monitor_count must be 1..=4 for QuadDesk virtual arc, got {}",
                self.monitor_count
            )));
        }
        if self.width < 1280 || self.height < 720 {
            return Err(HostError::InvalidConfig(format!(
                "resolution {}x{} is below minimum 1280x720",
                self.width, self.height
            )));
        }
        if self.refresh_hz < 30 || self.refresh_hz > 120 {
            return Err(HostError::InvalidConfig(format!(
                "refresh_hz {} out of supported range 30..=120",
                self.refresh_hz
            )));
        }
        Ok(())
    }

    /// Generates `vdd_settings.xml` compatible with MikeTheTech Virtual Display Driver (v23.12+).
    /// Typical install path on Windows 11: `C:\VirtualDisplayDriver\vdd_settings.xml`.
    pub fn render_vdd_settings_xml(&self) -> Result<String, HostError> {
        self.validate()?;
        let is_hdr = self.color_depth == ColorDepth::Hdr10Bit;
        let gpu_name = escape_xml(self.gpu_friendly_name.as_deref().unwrap_or("default"));

        Ok(format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<vdd_settings>
    <monitors>
        <count>{count}</count>
    </monitors>
    <gpu>
        <friendlyname>{gpu_name}</friendlyname>
    </gpu>
    <global>
        <g_refresh_rate>{hz}</g_refresh_rate>
    </global>
    <resolutions>
        <resolution>
            <width>{w}</width>
            <height>{h}</height>
            <refresh_rate>{hz}</refresh_rate>
        </resolution>
        <resolution>
            <width>1920</width>
            <height>1080</height>
            <refresh_rate>60</refresh_rate>
        </resolution>
        <resolution>
            <width>2560</width>
            <height>1440</height>
            <refresh_rate>60</refresh_rate>
        </resolution>
    </resolutions>
    <options>
        <logging>false</logging>
        <debuglogging>false</debuglogging>
        <CustomEdid>false</CustomEdid>
        <PreventSpoof>false</PreventSpoof>
        <CEAOverride>false</CEAOverride>
        <HardwareCursor>true</HardwareCursor>
        <SDR10bit>{sdr10}</SDR10bit>
        <HDRPlus>{hdr}</HDRPlus>
    </options>
</vdd_settings>
"#,
            count = self.monitor_count,
            gpu_name = gpu_name,
            hz = self.refresh_hz,
            w = self.width,
            h = self.height,
            sdr10 = is_hdr,
            hdr = is_hdr,
        ))
    }

    /// Generates legacy `option.txt` format (`C:\IddSampleDriver\option.txt`) for older MttVDD builds.
    pub fn render_legacy_option_txt(&self) -> Result<String, HostError> {
        self.validate()?;
        Ok(format!(
            "{count}\n{w}, {h}, {hz}\n1920, 1080, 60\n2560, 1440, 60\n",
            count = self.monitor_count,
            w = self.width,
            h = self.height,
            hz = self.refresh_hz,
        ))
    }

    pub fn write_xml_to(&self, path: &Path) -> Result<(), HostError> {
        let xml = self.render_vdd_settings_xml()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, xml)?;
        Ok(())
    }
}

/// Identifies virtual display adapters created by MttVDD / IddSampleDriver / compatible IddCx drivers.
pub fn is_virtual_display_adapter(adapter_description: &str) -> bool {
    let lower = adapter_description.to_ascii_lowercase();
    lower.contains("virtual display driver")
        || lower.contains("mttvdd")
        || lower.contains("iddsampledriver")
        || lower.contains("iddcx")
        || lower.contains("sudovda")
        || lower.contains("parsec virtual display")
}

fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_mttvdd_xml_for_quad_hdr() {
        let cfg = MttVddConfig {
            monitor_count: 4,
            width: 2560,
            height: 1440,
            refresh_hz: 60,
            color_depth: ColorDepth::Hdr10Bit,
            gpu_friendly_name: Some("NVIDIA GeForce RTX 4080".to_string()),
        };
        let xml = cfg.render_vdd_settings_xml().unwrap();
        assert!(xml.contains("<count>4</count>"));
        assert!(xml.contains("<width>2560</width>"));
        assert!(xml.contains("<HDRPlus>true</HDRPlus>"));
        assert!(xml.contains("NVIDIA GeForce RTX 4080"));
    }

    #[test]
    fn escapes_xml_special_characters_in_gpu_name() {
        let cfg = MttVddConfig {
            gpu_friendly_name: Some("RTX</friendlyname><evil>&\"'".to_string()),
            ..MttVddConfig::default()
        };
        let xml = cfg.render_vdd_settings_xml().unwrap();
        assert!(xml.contains("<friendlyname>RTX&lt;/friendlyname&gt;&lt;evil&gt;&amp;&quot;&apos;</friendlyname>"));
        assert!(!xml.contains("<evil>"));
    }

    #[test]
    fn detects_mttvdd_adapter_names() {
        assert!(is_virtual_display_adapter("Virtual Display Driver (MttVDD)"));
        assert!(is_virtual_display_adapter("IddSampleDriver Device HDR"));
        assert!(!is_virtual_display_adapter("NVIDIA GeForce RTX 4090"));
    }
}
