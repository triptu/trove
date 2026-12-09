//! Where one repo's state and clones live on disk. This is all a storage
//! backend gets from a repo, so a `Store` can be driven without a `Clove`.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub(crate) struct Layout {
    /// `~/.clove/repos/<id>`.
    pub state: PathBuf,
    /// `clone_root` as configured; see [`Layout::clone_root`] for where clones are.
    pub configured_root: PathBuf,
    /// Names the macOS volumes.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub repo: String,
    /// Labels the Linux volume.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub id: String,
    /// `image_size` from config, e.g. "300G".
    pub image_size: String,
    /// The repo's main checkout.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub source: PathBuf,
}

impl Layout {
    pub fn golden_dir(&self) -> PathBuf {
        self.state.join("golden")
    }
    pub fn golden_gen_dir(&self, generation: u32) -> PathBuf {
        self.golden_dir().join(format!("gen-{generation}"))
    }
    pub fn golden_mount(&self) -> PathBuf {
        self.state.join("mnt/golden")
    }
    /// A clone made ahead of time (see `spare`): its image and record.
    pub fn spare_dir(&self) -> PathBuf {
        self.state.join("spare")
    }
    /// Next to the clones: a mount point can only be renamed within its
    /// folder (EXDEV otherwise). Clone names never start with a dot.
    pub fn spare_mount(&self) -> PathBuf {
        self.clone_root().join(".clove-spare")
    }
    pub fn clones_dir(&self) -> PathBuf {
        self.state.join("clones")
    }
    pub fn clone_dir(&self, name: &str) -> PathBuf {
        self.clones_dir().join(name)
    }
    /// A clone's checkpoints (see `checkpoint`): meta, git state, and on
    /// macOS the frozen image, one folder each.
    pub fn checkpoints_dir(&self, name: &str) -> PathBuf {
        self.clone_dir(name).join("checkpoints")
    }
    pub fn checkpoint_dir(&self, name: &str, id: &str) -> PathBuf {
        self.checkpoints_dir(name).join(id)
    }
    /// Removed clones kept for `clove restore`, one folder per entry.
    pub fn trash_dir(&self) -> PathBuf {
        self.state.join("trash")
    }
    pub fn trash_entry(&self, id: &str) -> PathBuf {
        self.trash_dir().join(id)
    }
    /// Where clones appear: `clone_root`, unless the repo's Linux volume was
    /// mounted elsewhere (udisks picks /run/media/...), recorded in `state/mount`.
    /// Read each time: mounting the volume can record it.
    pub fn clone_root(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        if let Some(p) = self.recorded_mount() {
            return p;
        }
        self.configured_root.clone()
    }
    #[cfg(target_os = "linux")]
    pub fn recorded_mount(&self) -> Option<PathBuf> {
        let s = std::fs::read_to_string(self.state.join("mount")).ok()?;
        let s = s.trim();
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
    pub fn clone_mount(&self, name: &str) -> PathBuf {
        self.clone_root().join(name)
    }

    /// Clones with a `meta.json`, sorted.
    pub fn clone_names(&self) -> std::io::Result<Vec<String>> {
        let mut names = vec![];
        match std::fs::read_dir(self.clones_dir()) {
            Ok(rd) => {
                for e in rd.flatten() {
                    if e.path().join("meta.json").exists() {
                        names.push(e.file_name().to_string_lossy().to_string());
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        names.sort();
        Ok(names)
    }
}
