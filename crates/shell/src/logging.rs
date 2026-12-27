use std::path::Path;

use anyhow::{Context, Result};
use flexi_logger::{
    Cleanup, Criterion, Duplicate, FileSpec, Logger, LoggerHandle, Naming, detailed_format,
};

pub const LEVEL_ENV: &str = "GLASS_SHELL_LOG";
pub const REVISION: &str =
    git_version::git_version!(args = ["--always", "--dirty"], fallback = "unknown");

const QUIET: &str = "wgpu_core=warn, wgpu_hal=warn, naga=warn, zbus=warn, tracing=warn, \
                     system_tray=warn";
const LOGS_SCREEN_TEXT: &str = "cosmic_text=info";
const ROTATE_BYTES: u64 = 1 << 20;
const KEPT_FILES: usize = 3;

pub struct Log {
    handle: LoggerHandle,
    from_env: bool,
}

fn spec(level: &str) -> String {
    format!("{QUIET}, {level}, {LOGS_SCREEN_TEXT}")
}

impl Log {
    pub fn start(dir: &Path, name: &str) -> Result<Log> {
        let env = std::env::var(LEVEL_ENV).ok();
        let handle = Logger::try_with_str(spec(env.as_deref().unwrap_or("info")))
            .with_context(|| format!("bad {LEVEL_ENV}"))?
            .log_to_file(
                FileSpec::default()
                    .directory(dir)
                    .basename(name)
                    .suppress_timestamp(),
            )
            .append()
            .rotate(
                Criterion::Size(ROTATE_BYTES),
                Naming::Numbers,
                Cleanup::KeepLogFiles(KEPT_FILES),
            )
            .duplicate_to_stderr(if env.is_some() {
                Duplicate::All
            } else {
                Duplicate::Warn
            })
            .format(detailed_format)
            .start()
            .with_context(|| format!("start the log in {}", dir.display()))?;
        log_panics::init();
        Ok(Log {
            handle,
            from_env: env.is_some(),
        })
    }

    pub fn set_level(&self, level: &str) -> Result<()> {
        if !self.from_env {
            self.handle
                .parse_new_spec(&spec(level))
                .with_context(|| format!("bad log level {level:?}"))?;
        }
        Ok(())
    }
}
