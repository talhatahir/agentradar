//! The current git branch of a directory, read straight from the repository's
//! files. No `git` process is started, so this is cheap enough to repeat.

use std::fs;
use std::path::{Path, PathBuf};

/// Branch checked out in the repository containing `dir`, or a short commit
/// id when HEAD is detached. `None` when `dir` is not inside a repository.
pub fn branch(dir: &Path) -> Option<String> {
    let head = fs::read_to_string(git_dir(dir)?.join("HEAD")).ok()?;
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        let name = reference.strip_prefix("refs/heads/").unwrap_or(reference);
        return (!name.is_empty()).then(|| name.to_string());
    }
    let is_commit = head.len() >= 7 && head.bytes().all(|b| b.is_ascii_hexdigit());
    is_commit.then(|| head[..7].to_string())
}

/// Which checkout `dir` is in: `main` for a repository's own folder, the
/// worktree's name for a linked worktree (`git worktree add`), and `None`
/// outside a repository. A submodule counts as its own repository's main
/// checkout.
pub fn worktree(dir: &Path) -> Option<String> {
    let (git_dir, linked) = locate(dir)?;
    if !linked {
        return Some("main".to_string());
    }
    // A linked worktree's git directory is `<repo>/.git/worktrees/<name>`.
    let in_worktrees = git_dir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|name| name == "worktrees");
    if !in_worktrees {
        return Some("main".to_string());
    }
    git_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

/// Find the git directory for `start`, walking up through its parents.
fn git_dir(start: &Path) -> Option<PathBuf> {
    locate(start).map(|(dir, _)| dir)
}

/// The git directory for `start` and whether it was reached through a
/// `.git` file, as worktrees and submodules use to point elsewhere, rather
/// than being a `.git` directory.
fn locate(start: &Path) -> Option<(PathBuf, bool)> {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        let Ok(meta) = fs::metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            return Some((dot_git, false));
        }
        let pointer = fs::read_to_string(&dot_git).ok()?;
        let target = Path::new(pointer.trim().strip_prefix("gitdir:")?.trim());
        let target = if target.is_absolute() {
            target.to_path_buf()
        } else {
            dir.join(target)
        };
        return Some((target, true));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A fresh empty directory under the system temp folder.
    fn scratch(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "agentradar-git-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_branch_from_a_subdirectory() {
        let root = scratch("branch");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/feature/login\n").unwrap();
        let nested = root.join("src/deep");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(branch(&nested).as_deref(), Some("feature/login"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn detached_head_shows_a_short_commit() {
        let root = scratch("detached");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(
            root.join(".git/HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();

        assert_eq!(branch(&root).as_deref(), Some("0123456"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn follows_a_worktree_pointer_file() {
        let root = scratch("worktree");
        let real = root.join("main/.git/worktrees/side");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("HEAD"), "ref: refs/heads/side-branch\n").unwrap();
        let tree = root.join("side");
        fs::create_dir_all(&tree).unwrap();
        fs::write(tree.join(".git"), format!("gitdir: {}\n", real.display())).unwrap();

        assert_eq!(branch(&tree).as_deref(), Some("side-branch"));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn outside_a_repository_there_is_no_branch() {
        let root = scratch("plain");
        // The temp folder itself could sit inside a repository on an unusual
        // machine; only assert when it does not.
        if git_dir(&root).is_none() {
            assert_eq!(branch(&root), None);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_worktree_is_main_or_the_linked_worktrees_name() {
        let root = scratch("worktree");
        let repo = root.join("demo-shop");
        fs::create_dir_all(repo.join(".git/worktrees/login-fix")).unwrap();
        fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(repo.join("src")).unwrap();
        assert_eq!(worktree(&repo.join("src")).as_deref(), Some("main"));

        // A linked worktree: its `.git` file points into `.git/worktrees`.
        let linked = root.join("demo-shop-login");
        fs::create_dir_all(&linked).unwrap();
        fs::write(
            linked.join(".git"),
            format!(
                "gitdir: {}\n",
                repo.join(".git/worktrees/login-fix").display()
            ),
        )
        .unwrap();
        fs::write(
            repo.join(".git/worktrees/login-fix/HEAD"),
            "ref: refs/heads/feature/login\n",
        )
        .unwrap();
        assert_eq!(worktree(&linked).as_deref(), Some("login-fix"));
        assert_eq!(branch(&linked).as_deref(), Some("feature/login"));

        // A submodule's `.git` file points into `.git/modules`.
        let sub = repo.join("vendor/lib");
        fs::create_dir_all(repo.join(".git/modules/lib")).unwrap();
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();
        assert_eq!(worktree(&sub).as_deref(), Some("main"));

        assert_eq!(worktree(&root), None, "not in a repository");
        fs::remove_dir_all(&root).unwrap();
    }
}
