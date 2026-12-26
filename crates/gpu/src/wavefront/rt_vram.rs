//! Optional RT only. Driver counters are an instantaneous veto, never a
//! guarantee that the following allocation will succeed.
use wgpu::AdapterInfo;

#[cfg(any(target_os = "linux", test))]
fn read_free(bus: &str, vendor: u32, device: u32, read: impl Fn(&str) -> Option<String>) -> Option<u64> {
    // Match the exact domain:bus:device.function emitted by Vulkan. Do not
    // guess from a marketing name or the first installed render node.
    if bus.len() != 12
        || !bus.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b':',
            10 => b == b'.',
            11 => matches!(b, b'0'..=b'7'),
            _ => b.is_ascii_hexdigit(),
        })
    {
        return None;
    }
    let id = |name| u32::from_str_radix(read(name)?.trim().strip_prefix("0x")?, 16).ok();
    if id("vendor")? != vendor || id("device")? != device {
        return None;
    }
    let total = read("mem_info_vram_total")?.trim().parse::<u64>().ok()?;
    let used = read("mem_info_vram_used")?.trim().parse::<u64>().ok()?;
    total.checked_sub(used)
}

pub(super) fn available(info: &AdapterInfo) -> Option<u64> {
    #[cfg(target_os = "linux")]
    if info.device_type == wgpu::DeviceType::DiscreteGpu && info.backend == wgpu::Backend::Vulkan {
        let bus = &info.device_pci_bus_id;
        return read_free(bus, info.vendor, info.device, |name| {
            std::fs::read_to_string(std::path::Path::new("/sys/bus/pci/devices").join(bus).join(name)).ok()
        });
    }
    let _ = info;
    None
}

#[test]
fn rt_vram_rejects_missing_mismatched_and_inconsistent_counters() {
    let bus = "0000:03:00.0";
    let query = |vendor, device, used: &str| {
        read_free(bus, vendor, device, |key| {
            Some(
                match key {
                    "vendor" => "0x1002\n",
                    "device" => "0x7550\n",
                    "mem_info_vram_total" => "17179869184\n",
                    "mem_info_vram_used" => used,
                    _ => return None,
                }
                .to_owned(),
            )
        })
    };
    assert_eq!(query(0x1002, 0x7550, "4294967296\n"), Some(12 << 30));
    assert_eq!(query(0x1002, 0x7550, "17179869184"), Some(0));
    assert_eq!(query(0x1002, 0x7550, "17179869185"), None);
    assert_eq!(query(0x1002, 0x7550, "unavailable"), None);
    assert_eq!(query(0x1002, 0x7551, "1"), None);
    assert_eq!(query(0, 0x7550, "1"), None);
    assert_eq!(read_free(bus, 0, 0, |_| None), None);
    for invalid in ["", "../../etc/..", "0000:03:00.8", "/000:03:00.0"] {
        assert_eq!(read_free(invalid, 0, 0, |_| panic!("invalid path")), None);
    }
}
