//! Request-local video destinations. Nothing is stored in the design.
//! Preflight never reserves a path. Publication must still use the worker's
//! same-filesystem hard link, since a destination can appear after validation.
use super::{Options, Result, VideoProfile, validate};
use solidcraft_engine::{io::vfs, render::job::supersampled_dimensions};
use std::path::Path;

/// The profile determines both the container and the background.
pub(crate) struct Output {
    pub(crate) path: String,
    pub(crate) size: (u32, u32),
    pub(crate) profile: VideoProfile,
}

/// The camera, clip, studio, quality and seed come from a single request.
/// Only the extent and profile vary per destination.
pub(super) fn validate_pair(rows: &[Output]) -> Result<()> {
    use VideoProfile::{CoverageMov, CoverageWebm};
    if let [a, b] = rows
        && a.size == b.size
        && matches!((a.profile, b.profile), (CoverageMov, CoverageWebm) | (CoverageWebm, CoverageMov))
    {
        return Ok(());
    }
    Err("Paired video requires one WebM and one MOV of identical size.".into())
}

/// Map render passes back to consecutive file indices without reordering.
/// A client opts in per pair. Adjacent compatible files otherwise stay separate.
pub(super) fn groups(rows: &[Output], pair_starts: &[usize]) -> Result<Vec<std::ops::Range<usize>>> {
    if !(1..=8).contains(&rows.len()) || pair_starts.len() > rows.len() / 2 {
        return Err("Invalid video group count.".into());
    }
    let mut starts = pair_starts.iter().copied().peekable();
    let mut groups = Vec::with_capacity(rows.len() - pair_starts.len());
    let mut i = 0;
    while i < rows.len() {
        let end = if starts.next_if_eq(&i).is_some() {
            let pair = rows.get(i..i + 2).ok_or("Missing video companion.")?;
            validate_pair(pair).map_err(|e| format!("Video output {}: {e}", i + 1))?;
            i + 2
        } else {
            i + 1
        };
        groups.push(i..end);
        i = end;
    }
    if starts.next().is_some() {
        return Err("Video pairs must be ordered, disjoint and inside the output list.".into());
    }
    Ok(groups)
}

#[cfg(unix)]
type Directory = (u64, u64);
#[cfg(not(unix))]
type Directory = std::path::PathBuf;

fn destination(row: &Output, frames: usize) -> Result<(Directory, String)> {
    // Check scope before probing even the existence of a client-supplied path.
    vfs::check(&row.path).map_err(|e| e.to_string())?;
    vfs::check_new(&row.path).map_err(|e| e.to_string())?;
    let path = Path::new(&row.path);
    if validate(path, row.size, frames)? != row.profile {
        return Err("The video extension does not match the selected profile.".into());
    }
    supersampled_dimensions(row.size.0, row.size.1, 1).map_err(|e| e.to_string())?;
    let name = path.file_name().and_then(|n| n.to_str()).ok_or("Missing video filename.")?;
    // Path::file_name strips trailing separators and /. even for missing files.
    if !row.path.ends_with(name) {
        return Err("Choose a video file, not a directory.".into());
    }
    match std::fs::symlink_metadata(path) {
        Ok(_) => return Err("The video destination is already occupied.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let parent = path.parent().ok_or("Missing video folder.")?;
    let metadata = parent.metadata().map_err(|e| e.to_string())?;
    if !metadata.is_dir() || metadata.permissions().readonly() {
        return Err("Choose a writable video folder.".into());
    }
    #[cfg(unix)]
    let directory = {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino())
    };
    #[cfg(not(unix))]
    let directory = parent.canonicalize().map_err(|e| e.to_string())?;
    // Reject case-only variants conservatively, including on removable media.
    Ok((directory, name.to_lowercase()))
}

/// Check every row before requesting a host. The common frame count is the
/// selected export span, not the solver's inclusive endpoint.
pub(crate) fn preflight(rows: &[Output], frames: usize, base: &Options) -> Result<Vec<(String, Options, VideoProfile)>> {
    if !(1..=8).contains(&rows.len()) {
        return Err("Choose 1–8 video outputs.".into());
    }
    let mut destinations = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let key = destination(row, frames).map_err(|e| format!("Video output {}: {e}", i + 1))?;
        if let Some(first) = destinations.iter().position(|k| k == &key) {
            return Err(format!("Video output {} repeats the destination of output {}.", i + 1, first + 1));
        }
        destinations.push(key);
    }
    Ok(rows.iter().map(|row| (row.path.clone(), Options { size: row.size, ..base.clone() }, row.profile)).collect())
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_MP4_FRAMES, Workspace};
    use super::*;
    use VideoProfile::{CoverageMov, CoverageWebm, SceneMp4};

    fn base() -> Options {
        Options { size: (640, 480), quality: "draft", environment: Some("Studio".into()), shot: Some("A".into()) }
    }

    fn row(dir: &Path, file: &str, profile: VideoProfile) -> Output {
        Output { path: dir.join(file).to_str().unwrap().into(), size: (320, 180), profile }
    }

    #[test]
    fn mixed_groups_share_only_requested_neighbors_in_output_order() {
        let d = Path::new("out");
        let mut rows = [
            row(d, "hero.mp4", SceneMp4),
            row(d, "tall.webm", CoverageWebm),
            row(d, "tall.mov", CoverageMov),
            row(d, "square.mov", CoverageMov),
            row(d, "square.webm", CoverageWebm),
            row(d, "tail.mov", CoverageMov),
        ];
        for item in &mut rows[3..] {
            item.size = (108, 108);
        }
        assert_eq!(groups(&rows, &[1, 3]).unwrap(), [0..1, 1..3, 3..5, 5..6]);
        assert_eq!(groups(&rows, &[4]).unwrap(), [0..1, 1..2, 2..3, 3..4, 4..6]);
        assert_eq!(groups(&rows, &[]).unwrap(), [0..1, 1..2, 2..3, 3..4, 4..5, 5..6]);
        for invalid in [vec![0], vec![1, 1], vec![3, 4], vec![3, 1], vec![2], vec![5], vec![6], vec![usize::MAX], vec![0, 1, 2, 3]] {
            assert!(groups(&rows, &invalid).is_err());
        }
        rows[4].size = (108, 110);
        assert!(groups(&rows, &[1, 3]).is_err());
        assert!(groups(&[], &[]).is_err());
    }

    #[test]
    fn coverage_pair_needs_both_containers_and_one_extent() {
        let d = Path::new("out");
        let mut rows = [row(d, "a.webm", CoverageWebm), row(d, "b.mov", CoverageMov), row(d, "c.mp4", SceneMp4)];
        assert!(validate_pair(&rows[..2]).is_ok());
        assert!(validate_pair(&rows[1..]).is_err());
        assert!(validate_pair(&rows).is_err());
        assert!(validate_pair(&rows[..1]).is_err());
        assert!(validate_pair(&[]).is_err());
        rows.swap(0, 1);
        assert!(validate_pair(&rows[..2]).is_ok());
        rows[0].size = (180, 320);
        assert!(validate_pair(&rows[..2]).is_err());
        rows[0] = row(d, "another.webm", CoverageWebm);
        assert!(validate_pair(&rows[..2]).is_err());
    }

    #[test]
    fn video_outputs_keep_order_and_options_without_reserving_files() {
        let dir = Workspace::new(&std::env::temp_dir()).unwrap();
        let base = base();
        let mut rows = [row(&dir.0, "A.mp4", SceneMp4), row(&dir.0, "B.WeBM", CoverageWebm), row(&dir.0, "C.mov", CoverageMov)];
        rows[1].size = (180, 320);
        rows[2].size = (16, 16);
        let prepared = preflight(&rows, MAX_MP4_FRAMES, &base).unwrap();
        assert_eq!(prepared.len(), 3);
        for ((path, options, profile), row) in prepared.iter().zip(&rows) {
            assert_eq!(path, &row.path);
            assert_eq!(*profile, row.profile);
            assert_eq!(options.size, row.size);
            assert_eq!((options.quality, &options.environment, &options.shot), (base.quality, &base.environment, &base.shot));
        }
        assert_eq!(base.size, (640, 480));
        assert_eq!(dir.0.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn video_outputs_reject_the_entire_request_at_bounds_or_bad_second_row() {
        let dir = Workspace::new(&std::env::temp_dir()).unwrap();
        let mut rows: Vec<_> = (0..9).map(|i| row(&dir.0, &format!("{i}.mp4"), SceneMp4)).collect();
        assert!(preflight(&[], 1, &base()).is_err());
        assert!(preflight(&rows, 1, &base()).is_err());
        assert!(preflight(&rows[..8], 1, &base()).is_ok());
        for frames in [0, MAX_MP4_FRAMES + 1] {
            assert!(preflight(&rows[..2], frames, &base()).is_err());
        }
        for size in [(14, 16), (16, 17), (8194, 16), (8192, 8192), (u32::MAX - 1, u32::MAX - 1)] {
            rows[1].size = size;
            assert!(preflight(&rows[..2], 1, &base()).err().unwrap().contains("output 2"));
        }
        for bad in [
            row(&dir.0, "A.webm", SceneMp4),
            row(&dir.0, "A.mp4", CoverageMov),
            row(&dir.0, "A.avi", SceneMp4),
            row(Path::new("relative"), "A.mp4", SceneMp4),
            row(&dir.0, "missing/A.mp4", SceneMp4),
            row(&dir.0, "A.mp4/", SceneMp4),
            row(&dir.0, "0.mp4", SceneMp4),
            row(&dir.0, "./0.MP4", SceneMp4),
        ] {
            rows[1] = bad;
            assert!(preflight(&rows[..2], 1, &base()).is_err());
        }
        assert_eq!(dir.0.read_dir().unwrap().count(), 0);
    }

    #[test]
    fn video_outputs_respect_existing_files_and_read_only_scope() {
        let dir = Workspace::new(&std::env::temp_dir()).unwrap();
        let rows = [row(&dir.0, "first.mp4", SceneMp4), row(&dir.0, "second.mp4", SceneMp4)];
        let scope = vfs::PathScope::new([dir.0.clone()]).with_read_only([dir.0.clone()]);
        vfs::scoped(Some(scope), || {
            assert!(vfs::check(&rows[0].path).is_ok());
            assert!(preflight(&rows, 1, &base()).is_err());
        });
        std::fs::write(&rows[1].path, b"keep").unwrap();
        assert!(preflight(&rows, 1, &base()).is_err());
        assert_eq!(std::fs::read(&rows[1].path).unwrap(), b"keep");
        assert!(!Path::new(&rows[0].path).exists());
        std::fs::remove_file(&rows[1].path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn video_outputs_reject_aliases_and_dangling_links() {
        use std::os::unix::fs::symlink;
        let dir = Workspace::new(&std::env::temp_dir()).unwrap();
        let child = Workspace::new(&dir.0).unwrap();
        let alias = dir.0.join("alias");
        symlink(&child.0, &alias).unwrap();
        let first = row(&child.0, "movie.mp4", SceneMp4);
        let mut rows = [first, row(&dir.0, "movie.mp4", SceneMp4)];
        assert!(preflight(&rows, 1, &base()).is_ok());
        rows[1] = row(&alias, "movie.mp4", SceneMp4);
        assert!(preflight(&rows, 1, &base()).is_err());
        rows[1] = row(&alias, "../movie.mp4", SceneMp4);
        rows[0] = row(&dir.0, "movie.mp4", SceneMp4);
        assert!(preflight(&rows, 1, &base()).is_err());
        symlink("missing", &rows[0].path).unwrap();
        assert!(preflight(&rows[..1], 1, &base()).is_err());
        std::fs::remove_file(&rows[0].path).unwrap();
        std::fs::remove_file(alias).unwrap();
    }
}
