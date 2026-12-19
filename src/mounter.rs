//! Privileged helper: mounts the card read-only and unmounts it after an import.
//! It only ever acts on the single partition found at the configured USB port.
use crate::{
    automount::{CardState, Phase},
    reader::{Card, Located, ReaderStatus},
};

pub trait Platform {
    fn locate(&mut self) -> Result<Located, String>;
    fn mount(&mut self, card: &Card) -> Result<(), String>;
    fn unmount(&mut self, detach: bool) -> Result<(), String>;
    fn is_mounted(&mut self, card: &Card) -> Result<bool, String>;
    fn take_release(&mut self) -> Option<u64>;
}

enum Internal {
    Idle,
    Mounted(Card),
    Releasing(Card),
    Released(u64),
    Failed(u64, String),
}

pub struct Helper<P> {
    platform: P,
    state: Internal,
    note: String,
}

impl<P: Platform> Helper<P> {
    pub fn new(platform: P) -> Self {
        Self {
            platform,
            state: Internal::Idle,
            note: String::new(),
        }
    }

    pub fn tick(&mut self) -> CardState {
        let release = self.platform.take_release();
        let located = match self.platform.locate() {
            Ok(located) => located,
            Err(error) => {
                let seq = self.mounted_card().map(|card| card.diskseq);
                return CardState::new(
                    Phase::Error,
                    seq,
                    format!("Cannot inspect reader: {error}"),
                );
            }
        };
        if let Some(card) = self.mounted_card().cloned() {
            if let Some(report) = self.tick_mounted(&card, &located, release) {
                return report;
            }
        }
        self.tick_unmounted(located)
    }

    fn mounted_card(&self) -> Option<&Card> {
        match &self.state {
            Internal::Mounted(card) | Internal::Releasing(card) => Some(card),
            _ => None,
        }
    }

    /// Returns a report, or `None` when the mounted card is gone and the state is idle again.
    fn tick_mounted(
        &mut self,
        card: &Card,
        located: &Located,
        release: Option<u64>,
    ) -> Option<CardState> {
        if located.card.as_ref() != Some(card) {
            return match self.platform.unmount(true) {
                Ok(()) => {
                    self.state = Internal::Idle;
                    None
                }
                Err(error) => Some(CardState::new(
                    Phase::Error,
                    Some(card.diskseq),
                    format!("The card changed but could not be unmounted: {error}"),
                )),
            };
        }
        match self.platform.is_mounted(card) {
            Ok(true) => {}
            Ok(false) => {
                self.state = Internal::Failed(card.diskseq, "The card mount disappeared".into());
                return Some(self.report());
            }
            Err(error) => {
                return Some(CardState::new(
                    Phase::Error,
                    Some(card.diskseq),
                    format!("Cannot verify the card mount: {error}"),
                ))
            }
        }
        if matches!(self.state, Internal::Mounted(_)) && release == Some(card.diskseq) {
            self.state = Internal::Releasing(card.clone());
        }
        if matches!(self.state, Internal::Releasing(_)) {
            match self.platform.unmount(false) {
                Ok(()) => {
                    self.note.clear();
                    self.state = Internal::Released(card.diskseq);
                }
                Err(error) => self.note = format!("Waiting to unmount: {error}"),
            }
        }
        Some(self.report())
    }

    fn tick_unmounted(&mut self, located: Located) -> CardState {
        let Some(card) = located.card else {
            self.state = Internal::Idle;
            return match located.status {
                ReaderStatus::Ambiguous => CardState::new(
                    Phase::Ambiguous,
                    None,
                    "The card has several partitions; it is not mounted",
                ),
                ReaderStatus::ReaderAbsent => {
                    CardState::new(Phase::NoCard, None, "Card reader not found")
                }
                _ => CardState::new(Phase::NoCard, None, "No card inserted"),
            };
        };
        let keep = match &self.state {
            Internal::Released(seq) | Internal::Failed(seq, _) => *seq == card.diskseq,
            _ => false,
        };
        if !keep {
            self.state = self.mount_new(&card);
        }
        self.report()
    }

    fn mount_new(&mut self, card: &Card) -> Internal {
        if let Err(error) = self.platform.mount(card) {
            return Internal::Failed(card.diskseq, format!("Mounting failed: {error}"));
        }
        // The device number could have been reused while mounting; verify the card is unchanged.
        let verified = match self.platform.locate() {
            Ok(again) if again.card.as_ref() == Some(card) => {
                self.platform.is_mounted(card).unwrap_or(false)
            }
            _ => false,
        };
        if verified {
            self.note.clear();
            return Internal::Mounted(card.clone());
        }
        let detail = match self.platform.unmount(true) {
            Ok(()) => "The card changed while mounting; it was unmounted".to_string(),
            Err(error) => format!("The card changed while mounting and unmounting failed: {error}"),
        };
        Internal::Failed(card.diskseq, detail)
    }

    fn report(&self) -> CardState {
        match &self.state {
            Internal::Idle => CardState::new(Phase::NoCard, None, "No card inserted"),
            Internal::Mounted(card) => {
                CardState::new(Phase::Mounted, Some(card.diskseq), "Card mounted read-only")
            }
            Internal::Releasing(card) => CardState::new(
                Phase::Releasing,
                Some(card.diskseq),
                if self.note.is_empty() {
                    "Unmounting the card".to_string()
                } else {
                    self.note.clone()
                },
            ),
            Internal::Released(seq) => CardState::new(
                Phase::Released,
                Some(*seq),
                "Card unmounted after import. Remove and reinsert it to import again.",
            ),
            Internal::Failed(seq, message) => {
                CardState::new(Phase::Failed, Some(*seq), message.clone())
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub fn run() -> Result<(), String> {
    use crate::automount;
    use std::{env, path::PathBuf, time::Duration};
    use tracing::{error, info};
    let reader = env::var_os("IMPORTER_READER_SYSFS")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or("IMPORTER_READER_SYSFS is required for automatic mounting")?;
    let source = PathBuf::from(env::var("IMPORTER_SOURCE").unwrap_or_else(|_| "/card".into()));
    let dir =
        PathBuf::from(env::var("IMPORTER_STATE_DIR").unwrap_or_else(|_| "/run/importer".into()));
    let devices =
        PathBuf::from(env::var("IMPORTER_DEVICE_DIR").unwrap_or_else(|_| "/host-dev".into()));
    info!(
        reader = %reader.display(),
        target = %source.display(),
        devices = %devices.display(),
        "Mount helper started"
    );
    let mut helper = Helper::new(linux::System {
        reader,
        target: source,
        devices,
        dir: dir.clone(),
    });
    let mut last = None;
    loop {
        let state = helper.tick();
        let summary = (state.phase, state.diskseq, state.message.clone());
        if last.as_ref() != Some(&summary) {
            info!(phase = ?summary.0, diskseq = ?summary.1, message = %summary.2, "Mount state changed");
            last = Some(summary);
        }
        if let Err(error) = automount::write_state(&dir, &state) {
            error!(%error, "Cannot write mount state");
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(not(target_os = "linux"))]
pub fn run() -> Result<(), String> {
    Err("Automatic mounting is only supported on Linux".into())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use crate::{automount, reader};
    use std::{
        ffi::CString,
        fs,
        os::unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt},
        },
        path::PathBuf,
    };

    pub struct System {
        pub reader: PathBuf,
        pub target: PathBuf,
        pub devices: PathBuf,
        pub dir: PathBuf,
    }

    fn cstring(path: &std::path::Path) -> Result<CString, String> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| "Path contains a NUL byte".into())
    }

    fn split_dev(dev: &str) -> Option<(u32, u32)> {
        let (major, minor) = dev.split_once(':')?;
        Some((major.parse().ok()?, minor.parse().ok()?))
    }

    impl Platform for System {
        fn locate(&mut self) -> Result<Located, String> {
            reader::locate(&self.reader)
        }

        fn mount(&mut self, card: &Card) -> Result<(), String> {
            let node = self.devices.join(&card.name);
            let metadata = fs::metadata(&node).map_err(|e| format!("Cannot open {node:?}: {e}"))?;
            let (major, minor) = split_dev(&card.dev).ok_or("Invalid device number")?;
            if !metadata.file_type().is_block_device()
                || libc::major(metadata.rdev()) != major
                || libc::minor(metadata.rdev()) != minor
            {
                return Err(format!("{node:?} is not the detected card partition"));
            }
            let source = cstring(&node)?;
            let target = cstring(&self.target)?;
            // SAFETY: getuid/getgid have no preconditions.
            let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
            let options = CString::new(format!("uid={uid},gid={gid},umask=0222"))
                .map_err(|_| "Invalid mount options")?;
            let flags = libc::MS_RDONLY | libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
            let mut last = String::from("no filesystem type tried");
            for kind in ["exfat", "vfat"] {
                let kind_c = CString::new(kind).map_err(|_| "Invalid filesystem")?;
                // SAFETY: all pointers are valid NUL-terminated strings for the call.
                let result = unsafe {
                    libc::mount(
                        source.as_ptr(),
                        target.as_ptr(),
                        kind_c.as_ptr(),
                        flags,
                        options.as_ptr().cast(),
                    )
                };
                if result == 0 {
                    return Ok(());
                }
                let error = std::io::Error::last_os_error();
                last = format!("{kind}: {error}");
                if error.raw_os_error() != Some(libc::EINVAL) {
                    break;
                }
            }
            Err(last)
        }

        fn unmount(&mut self, detach: bool) -> Result<(), String> {
            let target = cstring(&self.target)?;
            let flags = if detach { libc::MNT_DETACH } else { 0 };
            // SAFETY: the pointer is a valid NUL-terminated string for the call.
            if unsafe { libc::umount2(target.as_ptr(), flags) } == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error().to_string())
            }
        }

        fn is_mounted(&mut self, card: &Card) -> Result<bool, String> {
            let info = fs::read_to_string("/proc/self/mountinfo")
                .map_err(|e| format!("Cannot read mountinfo: {e}"))?;
            let target = self.target.to_string_lossy();
            Ok(info.lines().any(|line| {
                let mut fields = line.split(' ');
                fields.nth(2) == Some(card.dev.as_str()) && fields.nth(1) == Some(&*target)
            }))
        }

        fn take_release(&mut self) -> Option<u64> {
            automount::take_release(&self.dir)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    #[derive(Default)]
    struct World {
        located: VecDeque<Result<Located, String>>,
        steady: Option<Located>,
        mounted: bool,
        mounts: u32,
        unmounts: Vec<bool>,
        mount_error: Option<String>,
        busy: bool,
        release: Option<u64>,
    }

    struct Fake(Rc<RefCell<World>>);

    impl Platform for Fake {
        fn locate(&mut self) -> Result<Located, String> {
            let mut w = self.0.borrow_mut();
            match w.located.pop_front() {
                Some(next) => next,
                None => Ok(w.steady.clone().unwrap()),
            }
        }
        fn mount(&mut self, _: &Card) -> Result<(), String> {
            let mut w = self.0.borrow_mut();
            w.mounts += 1;
            match w.mount_error.clone() {
                Some(error) => Err(error),
                None => {
                    w.mounted = true;
                    Ok(())
                }
            }
        }
        fn unmount(&mut self, detach: bool) -> Result<(), String> {
            let mut w = self.0.borrow_mut();
            w.unmounts.push(detach);
            if w.busy && !detach {
                return Err("busy".into());
            }
            w.mounted = false;
            Ok(())
        }
        fn is_mounted(&mut self, _: &Card) -> Result<bool, String> {
            Ok(self.0.borrow().mounted)
        }
        fn take_release(&mut self) -> Option<u64> {
            self.0.borrow_mut().release.take()
        }
    }

    fn card(seq: u64) -> Card {
        Card {
            name: "sde1".into(),
            dev: "8:65".into(),
            diskseq: seq,
        }
    }

    fn present(seq: u64) -> Located {
        Located {
            status: ReaderStatus::PartitionDetected,
            card: Some(card(seq)),
        }
    }

    fn absent() -> Located {
        Located {
            status: ReaderStatus::NoPartition,
            card: None,
        }
    }

    fn setup(located: Located) -> (Helper<Fake>, Rc<RefCell<World>>) {
        let world = Rc::new(RefCell::new(World {
            steady: Some(located),
            ..World::default()
        }));
        (Helper::new(Fake(world.clone())), world)
    }

    fn set(world: &Rc<RefCell<World>>, located: Located) {
        world.borrow_mut().steady = Some(located);
    }

    #[test]
    fn mounts_once_and_stays_mounted() {
        let (mut helper, world) = setup(present(24));
        assert_eq!(helper.tick().phase, Phase::Mounted);
        assert_eq!(helper.tick().phase, Phase::Mounted);
        assert_eq!(world.borrow().mounts, 1);
    }

    #[test]
    fn release_unmounts_and_does_not_remount_same_card() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        world.borrow_mut().release = Some(24);
        assert_eq!(helper.tick().phase, Phase::Released);
        assert_eq!(helper.tick().phase, Phase::Released);
        assert_eq!(world.borrow().mounts, 1);
        assert_eq!(world.borrow().unmounts, [false]);
        set(&world, absent());
        assert_eq!(helper.tick().phase, Phase::NoCard);
        set(&world, present(25));
        assert_eq!(helper.tick().phase, Phase::Mounted);
        assert_eq!(world.borrow().mounts, 2);
    }

    #[test]
    fn release_for_another_card_is_ignored() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        world.borrow_mut().release = Some(23);
        assert_eq!(helper.tick().phase, Phase::Mounted);
        assert!(world.borrow().unmounts.is_empty());
    }

    #[test]
    fn busy_unmount_is_retried_without_forcing() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        world.borrow_mut().busy = true;
        world.borrow_mut().release = Some(24);
        assert_eq!(helper.tick().phase, Phase::Releasing);
        assert_eq!(helper.tick().phase, Phase::Releasing);
        world.borrow_mut().busy = false;
        assert_eq!(helper.tick().phase, Phase::Released);
        assert_eq!(world.borrow().unmounts, [false, false, false]);
    }

    #[test]
    fn removal_detaches_and_reinsertion_mounts_again() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        set(&world, absent());
        assert_eq!(helper.tick().phase, Phase::NoCard);
        assert_eq!(world.borrow().unmounts, [true]);
        set(&world, present(25));
        assert_eq!(helper.tick().phase, Phase::Mounted);
    }

    #[test]
    fn swap_with_same_device_name_is_detected_by_incarnation() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        set(&world, present(25));
        let state = helper.tick();
        assert_eq!((state.phase, state.diskseq), (Phase::Mounted, Some(25)));
        assert_eq!(world.borrow().unmounts, [true]);
        assert_eq!(world.borrow().mounts, 2);
    }

    #[test]
    fn mount_failure_is_not_retried_until_card_changes() {
        let (mut helper, world) = setup(present(24));
        world.borrow_mut().mount_error = Some("bad filesystem".into());
        assert_eq!(helper.tick().phase, Phase::Failed);
        assert_eq!(helper.tick().phase, Phase::Failed);
        assert_eq!(world.borrow().mounts, 1);
        world.borrow_mut().mount_error = None;
        set(&world, present(25));
        assert_eq!(helper.tick().phase, Phase::Mounted);
    }

    #[test]
    fn card_changing_during_mount_is_unmounted() {
        let (mut helper, world) = setup(present(24));
        world.borrow_mut().located.push_back(Ok(present(24)));
        world.borrow_mut().located.push_back(Ok(present(25)));
        let state = helper.tick();
        assert_eq!(state.phase, Phase::Failed);
        assert!(!world.borrow().mounted);
    }

    #[test]
    fn disappearing_mount_fails_closed() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        world.borrow_mut().mounted = false;
        assert_eq!(helper.tick().phase, Phase::Failed);
        assert_eq!(helper.tick().phase, Phase::Failed);
        assert_eq!(world.borrow().mounts, 1);
    }

    #[test]
    fn ambiguous_card_is_never_mounted() {
        let (mut helper, world) = setup(Located {
            status: ReaderStatus::Ambiguous,
            card: None,
        });
        assert_eq!(helper.tick().phase, Phase::Ambiguous);
        assert_eq!(world.borrow().mounts, 0);
    }

    #[test]
    fn inspection_error_keeps_mount_but_reports_error() {
        let (mut helper, world) = setup(present(24));
        helper.tick();
        world.borrow_mut().located.push_back(Err("sysfs".into()));
        let state = helper.tick();
        assert_eq!(state.phase, Phase::Error);
        assert!(world.borrow().mounted);
        assert_eq!(helper.tick().phase, Phase::Mounted);
    }
}
