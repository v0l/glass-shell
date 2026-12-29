use anyhow::{Context, Result};
use smithay_client_toolkit::output::{OutputHandler, OutputInfo, OutputState};
use smithay_client_toolkit::reexports::client::globals::registry_queue_init;
use smithay_client_toolkit::reexports::client::protocol::wl_output::WlOutput;
use smithay_client_toolkit::reexports::client::{Connection, QueueHandle};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::{delegate_output, delegate_registry, registry_handlers};

struct Seen {
    registry: RegistryState,
    outputs: OutputState,
}

#[derive(serde::Serialize)]
pub struct Screen {
    pub name: String,
    pub scale: f64,
    pub size: Option<(i32, i32)>,
}

#[derive(serde::Serialize)]
pub struct Compositor {
    pub session_lock: bool,
    pub outputs: Vec<Screen>,
}

pub fn compositor() -> Result<Compositor> {
    let connection = Connection::connect_to_env().context("connect to the compositor")?;
    let (globals, mut queue) =
        registry_queue_init::<Seen>(&connection).context("read the globals")?;
    let qh = queue.handle();
    let session_lock = globals.contents().with_list(|list| {
        list.iter()
            .any(|global| global.interface == "ext_session_lock_manager_v1")
    });
    let mut seen = Seen {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
    };
    queue.roundtrip(&mut seen).context("read the outputs")?;
    queue.roundtrip(&mut seen).context("read the outputs")?;
    let outputs = seen
        .outputs
        .outputs()
        .filter_map(|output| seen.outputs.info(&output))
        .map(|info| Screen {
            name: info.name.clone().unwrap_or_default(),
            scale: scale(&info),
            size: info.logical_size,
        })
        .collect();
    Ok(Compositor {
        session_lock,
        outputs,
    })
}

fn scale(info: &OutputInfo) -> f64 {
    let mode = info.modes.iter().find(|mode| mode.current);
    match (mode, info.logical_size) {
        (Some(mode), Some((width, height))) if width + height > 0 => {
            f64::from(mode.dimensions.0 + mode.dimensions.1) / f64::from(width + height)
        }
        _ => f64::from(info.scale_factor),
    }
}

impl OutputHandler for Seen {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}
}

impl ProvidesRegistryState for Seen {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState];
}

delegate_output!(Seen);
delegate_registry!(Seen);
