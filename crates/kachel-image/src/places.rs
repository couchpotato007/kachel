//! Where the path of a picture is on the disk (ADR 0091, ADR 0092).

use std::path::PathBuf;

/// The directories that the paths of the pictures of a program start from.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// The root of the project, for a relative path.
    pub root: PathBuf,
    /// The home directory of the user, for `~/`.
    pub home: PathBuf,
    /// The directory that stands for `/` in a run with a fake file system (`--fake fs=DIR`).
    pub disk: Option<PathBuf>,
}

impl Places {
    /// The places of a project outside a run: `~/` is the home directory of the user.
    pub fn of(root: PathBuf) -> Places {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
        Places { root, home: home.unwrap_or("/".into()), disk: None }
    }

    /// The file that `path` names: below the home directory with `~/`, absolute, or relative to the project.
    pub fn file(&self, path: &str) -> PathBuf {
        let full = match path.strip_prefix("~/") {
            Some(below) => self.home.join(below),
            None => self.root.join(path),
        };
        match &self.disk {
            Some(disk) if path.starts_with('/') || path.starts_with("~/") => {
                disk.join(full.strip_prefix("/").unwrap_or(&full))
            }
            _ => full,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_in_the_project_the_home_directory_or_absolute() {
        let mut places = Places { root: "/project".into(), home: "/home/user".into(), disk: None };
        assert_eq!(places.file("a/b.png"), PathBuf::from("/project/a/b.png"));
        assert_eq!(places.file("~/b.png"), PathBuf::from("/home/user/b.png"));
        assert_eq!(places.file("/srv/b.png"), PathBuf::from("/srv/b.png"));
        assert_eq!(places.file("~b.png"), PathBuf::from("/project/~b.png"), "a name may start with ~");
        places.disk = Some("/tmp/fake".into());
        assert_eq!(places.file("a/b.png"), PathBuf::from("/project/a/b.png"), "the project is not faked");
        assert_eq!(places.file("~/b.png"), PathBuf::from("/tmp/fake/home/user/b.png"));
        assert_eq!(places.file("/srv/b.png"), PathBuf::from("/tmp/fake/srv/b.png"));
    }
}
