use super::*;
use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};

pub fn start(show_trial: bool) -> Result<Feed> {
    let mut nvml = Some(Nvml::init()?);
    let trial = show_trial
        .then(crate::trial_state::storage::State::local)
        .transpose()?;
    Ok(collect(trial, move || {
        if nvml.is_none() {
            nvml = Some(Nvml::init()?);
        }
        let result = sample(nvml.as_ref().expect("initialized"));
        if result.is_err() {
            nvml = None;
        }
        result
    }))
}

pub(super) fn inventory() -> Result<(Vec<Reading>, String)> {
    sample(&Nvml::init()?)
}

fn sample(nvml: &Nvml) -> Result<(Vec<Reading>, String)> {
    let mut readings = Vec::new();
    for index in 0..nvml.device_count()? {
        let device = nvml.device_by_index(index)?;
        let uuid = device.uuid()?;
        let memory = device.memory_info().ok();
        let utilization = device.utilization_rates().ok();
        let compute = device.running_compute_processes().ok();
        let graphics = device.running_graphics_processes().ok();
        // A single client can own both graphics and compute contexts.
        let processes = compute.as_ref().zip(graphics.as_ref()).map(|(c, g)| {
            c.iter()
                .chain(g)
                .map(|p| p.pid)
                .collect::<BTreeSet<_>>()
                .len()
        });
        let metrics = Metrics {
            memory_total_mib: memory.as_ref().map(|m| m.total >> 20),
            memory_used_mib: memory.map(|m| m.used.div_ceil(1 << 20)),
            gpu_percent: utilization.as_ref().map(|u| u.gpu),
            memory_percent: utilization.map(|u| u.memory),
            encoder_percent: device.encoder_utilization().ok().map(|u| u.utilization),
            decoder_percent: device.decoder_utilization().ok().map(|u| u.utilization),
            temperature_c: device.temperature(TemperatureSensor::Gpu).ok(),
            power_mw: device.power_usage().ok(),
            power_limit_mw: device.power_management_limit().ok(),
            fan_percent: device.fan_speed(0).ok(),
            compute_processes: compute.map(|p| p.len()),
            graphics_processes: graphics.map(|p| p.len()),
            processes,
        };
        readings.push(Reading {
            uuid,
            index,
            model: device.name()?,
            metrics,
        });
    }
    Ok((readings, nvml.sys_driver_version()?))
}

#[test]
#[ignore = "requires explicit access to a Linux NVIDIA host"]
fn verify_inventory_with_independent_diagnostic() -> Result<()> {
    let (rows, _) = sample(&Nvml::init()?)?;
    let diagnostic = crate::inspect::read()?;
    assert!(!rows.is_empty() && rows.len() == diagnostic.len());
    for row in &rows {
        let matched = diagnostic
            .iter()
            .find(|d| d.uuid == row.uuid)
            .expect("missing device");
        assert_eq!(row.model, matched.model);
        assert_eq!(
            row.metrics.memory_total_mib,
            matched.memory_total_mib.map(u64::from)
        );
        assert_eq!(
            row.metrics.power_limit_mw,
            matched.power_limit_w.map(|w| (w * 1000.0).round() as u32)
        );
    }
    println!("Verified {} devices against nvidia-smi by UUID", rows.len());
    Ok(())
}
