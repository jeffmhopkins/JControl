//! The capture thread: the InputCapture portal session and its libei connection.
//!
//! Everything here talks to the compositor; what to do is decided in [`super::state`] and
//! [`super::translate`], which are tested without one.

use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Instant;

use ashpd::desktop::Session;
use ashpd::desktop::input_capture::{
    Barrier, BarrierID, Capabilities, CreateSession2Options, CreateSessionOptions,
    InputCapture as Portal, ReleaseOptions, StartOptions,
};
use futures_util::StreamExt;
use jc_core::platform::{CapturedEvent, PlatformError, Sink};
use reis::ei;
use reis::event::{DeviceCapability, EiEvent};
use reis::tokio::EiConvertEventStream;

use super::barriers::{self, Edge, Zone};
use super::state::{Action, Input, State};
use super::translate::{EiInput, Held, Translator};
use super::{Command, DragCanceller};
use crate::wayland::displays::{self, StageMap};
use crate::wayland::kde;

/// The name JControl gives libei.
const EI_NAME: &str = "JControl";

fn os_error(op: &'static str, error: impl std::fmt::Display) -> PlatformError {
    PlatformError::Os {
        op,
        message: error.to_string(),
    }
}

/// Maps a portal error, telling a refusal by the user apart.
fn portal_error(op: &'static str, error: ashpd::Error) -> PlatformError {
    match error {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
            PlatformError::Denied("input capture")
        }
        other => os_error(op, other),
    }
}

/// The thread's body: sets up the session, says so on `ready`, then serves `commands` until
/// told to stop, the [`super::PortalCapture`] goes, or the session ends.
pub(super) fn serve(
    sink: Sink<CapturedEvent>,
    commands: tokio::sync::mpsc::UnboundedReceiver<Command>,
    ready: &mpsc::Sender<Result<(), PlatformError>>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            let _ = ready.send(Err(os_error("async runtime", e)));
            return;
        }
    };
    runtime.block_on(run(sink, commands, ready));
}

/// The open session.
struct Open {
    portal: Portal,
    session: Session<Portal>,
    bus: Option<zbus::Connection>,
    zones: Vec<Zone>,
    zone_set: u32,
    crossing: Option<Vec<Edge>>,
    map: StageMap,
    /// KDE Plasma: KWin's barrier rule, and the stage map from its Wayland outputs.
    plasma: bool,
}

/// The steps between a started session and an armed one, for [`arm`].
trait Arming {
    /// The compositor's EIS connection: the libei context and its events.
    type Ei;

    async fn connect_ei(&mut self) -> Result<Self::Ei, PlatformError>;
    async fn read_zones(&mut self) -> Result<(), PlatformError>;
    async fn apply_barriers(&mut self) -> Result<(), PlatformError>;
    async fn enable(&mut self) -> Result<(), PlatformError>;
}

/// Arms a started session, in the order the InputCapture portal documents. EIS comes first:
/// `ConnectToEIS` must precede `Enable`, and GNOME 50 refuses an `Enable` without it
/// ("Not connected to EIS").
async fn arm<S: Arming>(session: &mut S) -> Result<S::Ei, PlatformError> {
    let ei = session.connect_ei().await?;
    session.read_zones().await?;
    session.apply_barriers().await?;
    session.enable().await?;
    Ok(ei)
}

impl Open {
    /// Creates and starts the session, asking the user if need be. It captures nothing until
    /// [`arm`].
    async fn create() -> Result<Self, PlatformError> {
        let portal = Portal::new()
            .await
            .map_err(|e| portal_error("InputCapture", e))?;
        let capabilities = Capabilities::KEYBOARD | Capabilities::POINTER;
        // Version 2 of the portal creates, then starts; version 1 does both at once.
        let session = match portal
            .create_session2(CreateSession2Options::default())
            .await
        {
            Ok(session) => {
                portal
                    .start(
                        &session,
                        None,
                        StartOptions::default().set_capabilities(capabilities),
                    )
                    .await
                    .map_err(|e| portal_error("InputCapture.Start", e))?
                    .response()
                    .map_err(|e| portal_error("InputCapture.Start", e))?;
                session
            }
            Err(ashpd::Error::RequiresVersion(_, _)) => {
                portal
                    .create_session(
                        None,
                        CreateSessionOptions::default().set_capabilities(capabilities),
                    )
                    .await
                    .map_err(|e| portal_error("InputCapture.CreateSession", e))?
                    .0
            }
            Err(e) => return Err(portal_error("InputCapture.CreateSession2", e)),
        };
        // Without Mutter's display settings (another desktop), stage and desktop are taken
        // to be the same; on Plasma the map comes from KWin's outputs.
        let plasma = kde::running_plasma();
        let bus = zbus::Connection::session().await.ok();
        let map = read_map(plasma, bus.as_ref())
            .await
            .unwrap_or(StageMap::IDENTITY);
        Ok(Self {
            portal,
            session,
            bus,
            zones: Vec::new(),
            zone_set: 0,
            crossing: None,
            map,
            plasma,
        })
    }

    async fn refresh_map(&mut self) {
        if let Ok(map) = read_map(self.plasma, self.bus.as_ref()).await {
            self.map = map;
        }
    }

    /// Moves the barriers: the portal changes them only while the session is disabled.
    /// Returns whether the session was disabled, which ends any capture, with the result.
    async fn rebarrier(&mut self) -> (bool, Result<(), PlatformError>) {
        if let Err(e) = self.portal.disable(&self.session, Default::default()).await {
            return (false, Err(portal_error("InputCapture.Disable", e)));
        }
        let result = self.apply_barriers().await;
        // Enabled again even when the barriers were refused, so the old ones still work.
        let result = self.enable().await.and(result);
        (true, result)
    }

    async fn release(&self, id: Option<u32>) {
        // A capture the compositor already ended can't be released; that is no failure.
        let _ = self
            .portal
            .release(
                &self.session,
                ReleaseOptions::default().set_activation_id(id),
            )
            .await;
    }

    async fn close(&self) {
        let _ = self.portal.disable(&self.session, Default::default()).await;
        let _ = self.session.close().await;
    }
}

impl Arming for Open {
    type Ei = (ei::Context, EiConvertEventStream);

    async fn connect_ei(&mut self) -> Result<Self::Ei, PlatformError> {
        let fd = self
            .portal
            .connect_to_eis(&self.session, Default::default())
            .await
            .map_err(|e| portal_error("InputCapture.ConnectToEIS", e))?;
        let context = ei::Context::new(UnixStream::from(fd)).map_err(|e| os_error("libei", e))?;
        // The compositor counts the client as connected once it has handled the handshake.
        let (_connection, events) = context
            .handshake_tokio(EI_NAME, ei::handshake::ContextType::Receiver)
            .await
            .map_err(|e| os_error("libei handshake", e))?;
        Ok((context, events))
    }

    async fn read_zones(&mut self) -> Result<(), PlatformError> {
        let zones = self
            .portal
            .zones(&self.session, Default::default())
            .await
            .map_err(|e| portal_error("InputCapture.GetZones", e))?
            .response()
            .map_err(|e| portal_error("InputCapture.GetZones", e))?;
        self.zone_set = zones.zone_set();
        self.zones = zones
            .regions()
            .iter()
            .map(|region| Zone {
                x: region.x_offset(),
                y: region.y_offset(),
                width: region.width(),
                height: region.height(),
            })
            .collect();
        Ok(())
    }

    async fn apply_barriers(&mut self) -> Result<(), PlatformError> {
        // KWin refuses any barrier that isn't a whole screen edge (`kde::barriers`).
        let plan = if self.plasma {
            kde::barriers::barriers
        } else {
            barriers::barriers
        };
        let positions = plan(&self.zones, self.crossing.as_deref(), self.map);
        let barriers: Vec<Barrier> = positions
            .iter()
            .zip(1_u32..)
            .filter_map(|(&position, id)| BarrierID::new(id).map(|id| Barrier::new(id, position)))
            .collect();
        let answer = self
            .portal
            .set_pointer_barriers(&self.session, &barriers, self.zone_set, Default::default())
            .await
            .map_err(|e| portal_error("InputCapture.SetPointerBarriers", e))?
            .response()
            .map_err(|e| portal_error("InputCapture.SetPointerBarriers", e))?;
        // The compositor answers success even when it refused some barriers, which then
        // never fire; KWin refuses any that isn't a whole screen edge. Say which, so a layout
        // that never crosses leaves a trace (#91).
        let refused = refused_positions(&positions, answer.failed_barriers());
        if !refused.is_empty() {
            eprintln!(
                "jcontrol: the compositor refused {} of {} pointer barriers, so the pointer \
                 won't cross there: {refused:?}",
                refused.len(),
                positions.len()
            );
        }
        Ok(())
    }

    async fn enable(&mut self) -> Result<(), PlatformError> {
        self.portal
            .enable(&self.session, Default::default())
            .await
            .map_err(|e| portal_error("InputCapture.Enable", e))
    }
}

/// The stage map: Mutter's on GNOME, KWin's outputs on Plasma (read off this thread, so
/// the capture thread doesn't wait on the compositor).
async fn read_map(plasma: bool, bus: Option<&zbus::Connection>) -> Result<StageMap, PlatformError> {
    if plasma {
        return tokio::task::spawn_blocking(|| kde::displays::PlasmaDisplays::new()?.stage_map())
            .await
            .map_err(|e| os_error("Plasma's outputs", e))?;
    }
    match bus {
        Some(bus) => displays::read_stage_map(bus).await,
        None => Err(os_error("session bus", "not connected")),
    }
}

/// Tells `state` that JControl's own disable ended any capture, if the session was disabled.
fn ended_by_disable(state: &mut State, disabled: bool) -> Vec<Action> {
    if disabled {
        state.handle(Input::Deactivated { id: None }, Instant::now())
    } else {
        Vec::new()
    }
}

/// Does what `actions` that only end a capture ask, as the thread stops.
async fn end(open: &Open, actions: Vec<Action>, canceller: &mut Option<DragCanceller>) {
    for action in actions {
        match action {
            Action::Release { id } => open.release(id).await,
            Action::CancelDrag => cancel_drag(canceller),
            Action::Push(_) | Action::Enable => {}
        }
    }
}

/// The positions of the barriers the compositor refused, by their ids: barrier `n` is
/// `positions[n - 1]`, as [`Open::apply_barriers`] numbers them.
fn refused_positions(
    positions: &[(i32, i32, i32, i32)],
    refused: &[BarrierID],
) -> Vec<(i32, i32, i32, i32)> {
    refused
        .iter()
        .filter_map(|id| {
            let index = usize::try_from(id.get()).ok()?.checked_sub(1)?;
            positions.get(index).copied()
        })
        .collect()
}

/// Taps Escape through the canceller, if one is set.
fn cancel_drag(canceller: &mut Option<DragCanceller>) {
    if let Some(cancel) = canceller {
        cancel();
    }
}

/// libei's event, as the translator needs it; `None` for one it doesn't.
fn ei_input(event: &EiEvent) -> Option<EiInput> {
    Some(match event {
        EiEvent::PointerMotion(e) => EiInput::Motion { dx: e.dx, dy: e.dy },
        EiEvent::Button(e) => EiInput::Button {
            code: e.button,
            down: e.state == ei::button::ButtonState::Press,
        },
        EiEvent::ScrollDelta(e) => EiInput::Scroll { dx: e.dx, dy: e.dy },
        EiEvent::ScrollDiscrete(e) => EiInput::ScrollDiscrete {
            dx: e.discrete_dx,
            dy: e.discrete_dy,
        },
        EiEvent::KeyboardKey(e) => EiInput::Key {
            code: e.key,
            down: e.state == ei::keyboard::KeyState::Press,
        },
        EiEvent::Frame(_) => EiInput::Frame,
        _ => return None,
    })
}

async fn run(
    mut sink: Sink<CapturedEvent>,
    mut commands: tokio::sync::mpsc::UnboundedReceiver<Command>,
    ready: &mpsc::Sender<Result<(), PlatformError>>,
) {
    let mut open = match Open::create().await {
        Ok(open) => open,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // A second proxy for the signals, so their streams don't hold the session's borrowed.
    let signals = match Portal::new().await {
        Ok(signals) => signals,
        Err(e) => {
            open.close().await;
            let _ = ready.send(Err(portal_error("InputCapture", e)));
            return;
        }
    };
    let streams = async {
        let activated = signals
            .receive_activated()
            .await
            .map_err(|e| portal_error("InputCapture.Activated", e))?;
        let deactivated = signals
            .receive_deactivated()
            .await
            .map_err(|e| portal_error("InputCapture.Deactivated", e))?;
        let disabled = signals
            .receive_disabled()
            .await
            .map_err(|e| portal_error("InputCapture.Disabled", e))?;
        let zones_changed = signals
            .receive_zones_changed()
            .await
            .map_err(|e| portal_error("InputCapture.ZonesChanged", e))?;
        // Last, so that no signal of the armed session is missed.
        let (context, events) = arm(&mut open).await?;
        Ok::<_, PlatformError>((
            context,
            events,
            activated,
            deactivated,
            disabled,
            zones_changed,
        ))
    }
    .await;
    let (context, mut events, activated, deactivated, disabled, zones_changed) = match streams {
        Ok(streams) => streams,
        Err(e) => {
            open.close().await;
            let _ = ready.send(Err(e));
            return;
        }
    };
    let (mut activated, mut deactivated, mut disabled, mut zones_changed) = (
        Box::pin(activated),
        Box::pin(deactivated),
        Box::pin(disabled),
        Box::pin(zones_changed),
    );
    let _ = ready.send(Ok(()));

    let mut state = State::new(open.map);
    let mut translator = Translator::new(open.map.factor());
    let mut held = Held::default();
    let mut canceller: Option<DragCanceller> = None;

    loop {
        let deadline = state.deadline();
        let actions = tokio::select! {
            command = commands.recv() => match command {
                None => break,
                Some(Command::Stop(reply)) => {
                    end(&open, state.stop(), &mut canceller).await;
                    open.close().await;
                    let _ = reply.send(());
                    return;
                }
                Some(Command::Sink(new_sink)) => {
                    sink = new_sink;
                    Vec::new()
                }
                Some(Command::DragCanceller(new_canceller)) => {
                    canceller = new_canceller;
                    Vec::new()
                }
                Some(Command::Edges(edges, reply)) => {
                    open.crossing = edges;
                    let (disabled, result) = open.rebarrier().await;
                    let _ = reply.send(result);
                    ended_by_disable(&mut state, disabled)
                }
                Some(Command::Input(input)) => state.handle(input, Instant::now()),
            },
            Some(event) = events.next() => {
                match event {
                    Ok(EiEvent::SeatAdded(added)) => {
                        added.seat.bind_capabilities(
                            DeviceCapability::Pointer
                                | DeviceCapability::Keyboard
                                | DeviceCapability::Scroll
                                | DeviceCapability::Button,
                        );
                        let _ = context.flush();
                    }
                    Ok(EiEvent::Disconnected(_)) | Err(_) => break,
                    Ok(event) => {
                        // A device that goes, or is paused, holds nothing any more.
                        let inputs = match &event {
                            EiEvent::DeviceRemoved(gone) => held.release(&gone.device),
                            EiEvent::DevicePaused(paused) => held.release(&paused.device),
                            event => ei_input(event).into_iter().collect(),
                        };
                        for input in inputs {
                            if !state.capturing() {
                                break;
                            }
                            if let Some(device) = event.device() {
                                held.saw(device.clone(), input);
                            }
                            if let EiInput::Button { code, down } = input {
                                state.handle(Input::Button { code, down }, Instant::now());
                            }
                            if let Some(captured) = translator.translate(input) {
                                sink.push(captured);
                            }
                        }
                    }
                }
                Vec::new()
            },
            // JControl holds one InputCapture session at a time, so every signal is its own.
            Some(signal) = activated.next() => {
                translator.reset();
                held.clear();
                state.handle(
                    Input::Activated {
                        id: signal.activation_id(),
                        at: signal
                            .cursor_position()
                            .map(|(x, y)| (f64::from(x), f64::from(y))),
                    },
                    Instant::now(),
                )
            },
            Some(signal) = deactivated.next() => {
                state.handle(Input::Deactivated { id: signal.activation_id() }, Instant::now())
            },
            Some(_) = disabled.next() => state.handle(Input::Disabled, Instant::now()),
            Some(_) = zones_changed.next() => {
                open.refresh_map().await;
                state.set_map(open.map);
                translator.set_factor(open.map.factor());
                if open.read_zones().await.is_ok() {
                    // Refused barriers leave the old ones, which still mostly fit.
                    let (disabled, _) = open.rebarrier().await;
                    ended_by_disable(&mut state, disabled)
                } else {
                    Vec::new()
                }
            },
            () = async {
                match deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
                    None => std::future::pending().await,
                }
            } => state.handle(Input::Tick(Instant::now()), Instant::now()),
        };
        for action in actions {
            match action {
                Action::Push(event) => {
                    sink.push(event);
                }
                Action::Release { id } => {
                    translator.reset();
                    open.release(id).await;
                }
                Action::Enable => {
                    let _ = open.enable().await;
                }
                // After the release above, so the compositor delivers the Escape.
                Action::CancelDrag => cancel_drag(&mut canceller),
            }
        }
    }
    // The libei connection or the command channel ended: give everything back. A runtime
    // that is still there is told, or it would keep driving a peer with no input to send.
    for action in state.handle(Input::Deactivated { id: None }, Instant::now()) {
        match action {
            Action::Push(event) => {
                eprintln!("jcontrol: the compositor ended input capture");
                sink.push(event);
            }
            Action::CancelDrag => cancel_drag(&mut canceller),
            Action::Release { .. } | Action::Enable => {}
        }
    }
    end(&open, state.stop(), &mut canceller).await;
    open.close().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u32) -> BarrierID {
        BarrierID::new(n).expect("not zero")
    }

    /// A compositor that, like GNOME 50, refuses to enable a session without EIS.
    #[derive(Default)]
    struct StrictCompositor {
        steps: Vec<&'static str>,
        refused_step: Option<&'static str>,
    }

    impl StrictCompositor {
        fn step(&mut self, step: &'static str) -> Result<(), PlatformError> {
            self.steps.push(step);
            if self.refused_step == Some(step) {
                return Err(os_error(step, "refused"));
            }
            Ok(())
        }
    }

    impl Arming for StrictCompositor {
        type Ei = ();

        async fn connect_ei(&mut self) -> Result<(), PlatformError> {
            self.step("ConnectToEIS")
        }

        async fn read_zones(&mut self) -> Result<(), PlatformError> {
            self.step("GetZones")
        }

        async fn apply_barriers(&mut self) -> Result<(), PlatformError> {
            self.step("SetPointerBarriers")
        }

        async fn enable(&mut self) -> Result<(), PlatformError> {
            if !self.steps.contains(&"ConnectToEIS") {
                return Err(os_error("InputCapture.Enable", "Not connected to EIS"));
            }
            self.step("Enable")
        }
    }

    fn arm_now(compositor: &mut StrictCompositor) -> Result<(), PlatformError> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime")
            .block_on(arm(compositor))
    }

    #[test]
    fn eis_is_connected_before_the_session_is_enabled() {
        let mut compositor = StrictCompositor::default();
        assert_eq!(arm_now(&mut compositor), Ok(()));
        assert_eq!(
            compositor.steps,
            ["ConnectToEIS", "GetZones", "SetPointerBarriers", "Enable"]
        );
    }

    #[test]
    fn a_session_without_eis_is_never_enabled() {
        let mut compositor = StrictCompositor {
            refused_step: Some("ConnectToEIS"),
            ..StrictCompositor::default()
        };
        assert!(arm_now(&mut compositor).is_err());
        assert_eq!(compositor.steps, ["ConnectToEIS"]);
    }

    #[test]
    fn refused_barriers_are_named_by_their_positions() {
        let positions = [(0, 0, 0, 1079), (1919, 0, 1919, 1079), (0, 0, 1919, 0)];
        assert_eq!(refused_positions(&positions, &[]), []);
        assert_eq!(
            refused_positions(&positions, &[id(3), id(1)]),
            [(0, 0, 1919, 0), (0, 0, 0, 1079)]
        );
        // An id the compositor made up names nothing.
        assert_eq!(refused_positions(&positions, &[id(4)]), []);
    }
}
