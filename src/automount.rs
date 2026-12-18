//! State shared between the unprivileged web service and the mount helper.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const STATE_FILE: &str = "state.json";
const RELEASE_FILE: &str = "release";
const STALE_AFTER_SECS: u64 = 10;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    NoCard,
    Ambiguous,
    Mounted,
    Releasing,
    Released,
    Failed,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CardState {
    pub phase: Phase,
    pub diskseq: Option<u64>,
    pub message: String,
    pub updated: u64,
}

impl CardState {
    pub fn new(phase: Phase, diskseq: Option<u64>, message: impl Into<String>) -> Self {
        Self {
            phase,
            diskseq,
            message: message.into(),
            updated: 0,
        }
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn write_state(dir: &Path, state: &CardState) -> io::Result<()> {
    let mut state = state.clone();
    state.updated = now();
    let temporary = dir.join(format!("{STATE_FILE}.tmp"));
    fs::write(
        &temporary,
        serde_json::to_vec(&state).map_err(io::Error::other)?,
    )?;
    fs::rename(temporary, dir.join(STATE_FILE))
}

pub fn read_state(dir: &Path) -> CardState {
    let unavailable = |message: String| CardState::new(Phase::Error, None, message);
    let text = match fs::read_to_string(dir.join(STATE_FILE)) {
        Ok(text) => text,
        Err(error) => return unavailable(format!("Mount helper has not reported yet: {error}")),
    };
    match serde_json::from_str::<CardState>(&text) {
        Ok(state) if now().saturating_sub(state.updated) > STALE_AFTER_SECS => {
            unavailable("Mount helper is not responding".into())
        }
        Ok(state) => state,
        Err(error) => unavailable(format!("Mount helper state is unreadable: {error}")),
    }
}

/// Returns the incarnation of the card that is safely mounted for reading.
pub fn require_mounted(dir: &Path) -> Result<u64, String> {
    let state = read_state(dir);
    match (state.phase, state.diskseq) {
        (Phase::Mounted, Some(seq)) => Ok(seq),
        _ => Err(format!("No card is ready: {}", state.message)),
    }
}

pub fn request_release(dir: &Path, diskseq: u64) -> io::Result<()> {
    let temporary = dir.join(format!("{RELEASE_FILE}.tmp"));
    fs::write(&temporary, diskseq.to_string())?;
    fs::rename(temporary, dir.join(RELEASE_FILE))
}

pub fn take_release(dir: &Path) -> Option<u64> {
    let path: PathBuf = dir.join(RELEASE_FILE);
    let value = fs::read_to_string(&path).ok()?;
    fs::remove_file(&path).ok()?;
    value.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_and_requires_mounted_phase() {
        let dir = tempfile::tempdir().unwrap();
        assert!(require_mounted(dir.path()).is_err());
        write_state(
            dir.path(),
            &CardState::new(Phase::Released, Some(3), "done"),
        )
        .unwrap();
        assert!(require_mounted(dir.path()).is_err());
        write_state(dir.path(), &CardState::new(Phase::Mounted, Some(3), "ok")).unwrap();
        assert_eq!(require_mounted(dir.path()), Ok(3));
    }

    #[test]
    fn stale_state_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = CardState::new(Phase::Mounted, Some(3), "ok");
        state.updated = now() - 60;
        fs::write(
            dir.path().join(STATE_FILE),
            serde_json::to_vec(&state).unwrap(),
        )
        .unwrap();
        assert_eq!(read_state(dir.path()).phase, Phase::Error);
    }

    #[test]
    fn release_request_is_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(take_release(dir.path()), None);
        request_release(dir.path(), 9).unwrap();
        assert_eq!(take_release(dir.path()), Some(9));
        assert_eq!(take_release(dir.path()), None);
    }
}
