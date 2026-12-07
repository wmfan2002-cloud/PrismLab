//! Existing services keep their ownership and work. A release mismatch is a
//! user decision, never permission to kill, migrate, or replay another service.
use std::{sync::mpsc::Receiver, time::Duration};

use crate::{
    Result,
    config::{Options, fresh_id},
    connection::{Connection, InstallationMatch, existing},
    lifecycle::{Assets, ConnectionMode, Control, Event},
};

#[derive(Debug)]
pub enum Resolution {
    StartBundled,
    Attach(Connection, ConnectionMode),
    Closed,
}

fn closed(controls: &Receiver<Control>) -> bool {
    loop {
        match controls.try_recv() {
            Ok(Control::ShutdownAndExit) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                return true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return false,
            // No prompt is pending here. Earlier loaded/stale choice messages grant nothing.
            _ => {}
        }
    }
}

fn same_endpoint(left: &Connection, right: &Connection) -> bool {
    left.service_id == right.service_id && left.launch_url() == right.launch_url()
}

pub fn resolve(
    options: &Options,
    assets: &Assets,
    controls: &Receiver<Control>,
    notify: &impl Fn(Event),
) -> Result<Resolution> {
    'inspect: loop {
        if closed(controls) {
            return Ok(Resolution::Closed);
        }
        let candidate = existing(options);
        if closed(controls) {
            return Ok(Resolution::Closed);
        }
        let Some(connection) = candidate? else {
            return Ok(Resolution::StartBundled);
        };
        let matched =
            connection.installation_match(&assets.web.join("index.html"), Duration::from_secs(4));
        if closed(controls) {
            return Ok(Resolution::Closed);
        }
        let matched = matched?;
        if matched == InstallationMatch::Current {
            // Re-read the authoritative anchor, token, workspace and live identity
            // after the extra HTTP reads; never attach a connection that changed meanwhile.
            let current = existing(options);
            if closed(controls) {
                return Ok(Resolution::Closed);
            }
            if let Some(current) = current?
                && same_endpoint(&connection, &current)
            {
                return Ok(Resolution::Attach(current, ConnectionMode::Existing));
            }
            continue;
        }
        let prompt_id = fresh_id()?;
        notify(Event::InstallationCheck {
            prompt_id: prompt_id.clone(),
            matched,
        });
        loop {
            match controls.recv() {
                Ok(Control::ShutdownAndExit) | Err(_) => return Ok(Resolution::Closed),
                Ok(Control::NavigationFailed) => {
                    return Err("无法显示版本核对页面；未授权沿用或停止后台。".into());
                }
                Ok(Control::InstallationChoice {
                    prompt_id: answer,
                    use_existing,
                }) if answer == prompt_id => {
                    if !use_existing {
                        continue 'inspect;
                    }
                    // This consent belongs to this particular external service,
                    // not to a new service appearing at the same port or in the same workspace.
                    let current = existing(options);
                    if closed(controls) {
                        return Ok(Resolution::Closed);
                    }
                    if let Some(current) = current?
                        && same_endpoint(&connection, &current)
                    {
                        return Ok(Resolution::Attach(
                            current,
                            ConnectionMode::ExistingUnverified,
                        ));
                    }
                    continue 'inspect;
                }
                // Loaded messages and answers for an obsolete prompt grant nothing.
                _ => {}
            }
        }
    }
}
