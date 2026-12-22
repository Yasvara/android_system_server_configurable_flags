// Copyright (C) 2026 The Android Open Source Project
// SPDX-License-Identifier: Apache-2.0

//! Pure Rust replacement for `flags_health_check` (disaster recovery binary).
//! Strictly ARMv9.2-A, zero SVE/SVE2.

use log::{error, info};
use std::process::ExitCode;

const SYSTEM_PROPERTY_PREFIX: &str = "persist.device_config.";
#[cfg(target_os = "android")]
const ATTEMPTED_BOOT_COUNT_PROPERTY: &str = "persist.device_config.attempted_boot_count";
#[cfg(target_os = "android")]
const RESET_PERFORMED_PROPERTY: &str = "device_config.reset_performed";
#[cfg(target_os = "android")]
const RESET_FLAGS_FILE_PATH: &str = "/data/server_configurable_flags/reset_flags";
#[cfg(target_os = "android")]
const ATTEMPTED_BOOT_COUNT_THRESHOLD: i32 = 4;

const CONFIGURATION_NAMESPACE: &str = "configuration";
const DISABLE_RESCUE_PARTY_FLAG: &str = "disable_rescue_party";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResetMode {
    BootFailure,
    UpdatableCrashing,
}

impl ResetMode {
    fn as_i32(self) -> i32 {
        match self {
            ResetMode::BootFailure => 0,
            ResetMode::UpdatableCrashing => 1,
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "BOOT_FAILURE" => Some(ResetMode::BootFailure),
            "UPDATABLE_CRASHING" => Some(ResetMode::UpdatableCrashing),
            _ => None,
        }
    }
}

fn validate_characters(segment: &str) -> bool {
    segment
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'@' | b'_' | b'.' | b'-'))
}

fn validate_experiment_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && !segment.ends_with('.')
        && validate_characters(segment)
}

fn make_system_property_name(category: &str, flag: &str) -> String {
    format!("{SYSTEM_PROPERTY_PREFIX}{category}.{flag}")
}

fn get_server_configurable_flag(category: &str, flag: &str, default_value: &str) -> String {
    if !validate_experiment_segment(category) {
        error!("GetServerConfigurableFlag invalid category name {category}");
        return default_value.to_owned();
    }
    if !validate_experiment_segment(flag) {
        error!("GetServerConfigurableFlag invalid flag name {flag}");
        return default_value.to_owned();
    }
    let key = make_system_property_name(category, flag);
    #[cfg(target_os = "android")]
    {
        match rustutils::android::system_properties::read(&key) {
            Ok(Some(val)) if !val.is_empty() => val,
            _ => default_value.to_owned(),
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = key;
        default_value.to_owned()
    }
}

#[cfg(target_os = "android")]
fn reset_all_flags() {
    use rustutils::android::system_properties;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut candidates = Vec::new();
    if let Err(e) = system_properties::foreach(|key, value| {
        if key != ATTEMPTED_BOOT_COUNT_PROPERTY
            && key.starts_with(SYSTEM_PROPERTY_PREFIX)
            && !value.is_empty()
        {
            candidates.push(key.to_owned());
        }
    }) {
        error!("ResetAllFlags failed to enumerate system properties: {e}");
        return;
    }

    let mut reset_flags = String::new();
    for key in candidates {
        if system_properties::write(&key, "").is_ok() {
            if !reset_flags.is_empty() {
                reset_flags.push(';');
            }
            reset_flags.push_str(&key);
            let _ = system_properties::write(RESET_PERFORMED_PROPERTY, "true");
        }
    }

    if !reset_flags.is_empty() {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o666)
            .open(RESET_FLAGS_FILE_PATH)
        {
            Ok(mut file) => match file.write_all(reset_flags.as_bytes()) {
                Ok(()) => info!("ResetAllFlags successfully write to file {RESET_FLAGS_FILE_PATH}"),
                Err(_) => info!("ResetAllFlags failed to write file {RESET_FLAGS_FILE_PATH}"),
            },
            Err(_) => info!("ResetAllFlags failed to open file {RESET_FLAGS_FILE_PATH}"),
        }
    }
}

fn server_configurable_flags_reset(reset_mode: ResetMode) {
    info!(
        "ServerConfigurableFlagsReset reset_mode value: {}",
        reset_mode.as_i32()
    );
    #[cfg(target_os = "android")]
    {
        use rustutils::android::system_properties;

        match reset_mode {
            ResetMode::BootFailure => {
                let fail_count = system_properties::read(ATTEMPTED_BOOT_COUNT_PROPERTY)
                    .ok()
                    .flatten()
                    .and_then(|s| s.trim().parse::<i32>().ok())
                    .unwrap_or(0);
                if fail_count < ATTEMPTED_BOOT_COUNT_THRESHOLD {
                    info!(
                        "ServerConfigurableFlagsReset attempted boot count is under threshold, skipping reset."
                    );
                    let _ = system_properties::write(
                        ATTEMPTED_BOOT_COUNT_PROPERTY,
                        &(fail_count + 1).to_string(),
                    );
                } else {
                    info!(
                        "ServerConfigurableFlagsReset attempted boot count reaches threshold, resetting flags."
                    );
                    reset_all_flags();
                }
            }
            ResetMode::UpdatableCrashing => {
                info!(
                    "ServerConfigurableFlagsReset updatable crashing detected, resetting flags."
                );
                reset_all_flags();
            }
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        error!("ServerConfigurableFlagsReset is not available for this build.");
    }
}

fn run(args: &[String]) -> ExitCode {
    if args.len() != 2 {
        error!("argc: {}, it should only be 2.", args.len());
        return ExitCode::FAILURE;
    }

    if get_server_configurable_flag(CONFIGURATION_NAMESPACE, DISABLE_RESCUE_PARTY_FLAG, "false")
        == "true"
    {
        info!("flags_heatlh_check is disabled by flag, skipping reset.");
        return ExitCode::SUCCESS;
    }

    let Some(reset_mode) = ResetMode::parse(&args[1]) else {
        error!("invalid reset mode: {}.", args[1]);
        return ExitCode::FAILURE;
    };

    server_configurable_flags_reset(reset_mode);
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    #[cfg(target_os = "android")]
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("flags_health_check")
            .with_max_level(log::LevelFilter::Info),
    );
    let args: Vec<String> = std::env::args().collect();
    run(&args)
}
