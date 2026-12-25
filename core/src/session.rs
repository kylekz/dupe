//! A whole scan: list, match identical files, match by looks, with progress and cancelling.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    hash::Hash,
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use rayon::prelude::*;

use crate::{
    FileId, Format, Group, MatchLevel, MediaFile, MediaInfo, MediaKind, ScanReport, SkipReason,
    Skipped,
    fingerprint::{self, Cancel, Fingerprint, FingerprintError, Picture},
    matching, probe,
    scan::{self, Listing, ScanOptions},
    video::{self, Clip, Ffmpeg},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    #[default]
    Listing,
    Identical,
    Photos,
    Videos,
    Done,
}

/// A group found so far, for the scanning screen.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupPreview {
    /// One of its files.
    pub path: PathBuf,
    pub copies: usize,
    pub level: MatchLevel,
}

/// A moment of a running scan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub stage: Stage,
    /// Files read so far, of `total`, or known not to need it. Never goes down; `total` is
    /// 0 until listing ends.
    pub done: usize,
    pub total: usize,
    /// How much of the work is done, from 0 to 1: a video takes longer than a photo, and
    /// most photos are read twice. Never goes down.
    pub share: f32,
    /// The file being read, relative to the root.
    pub current: Option<PathBuf>,
    /// The last few files read, newest last.
    pub recent: Vec<PathBuf>,
    pub groups: Vec<GroupPreview>,
    /// How many files were left out: [`Progress::left_out`] has them.
    pub skipped: usize,
}

/// Shared by the scan's threads and whoever watches it. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Progress(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    cancelled: std::sync::atomic::AtomicBool,
    snapshot: std::sync::Mutex<Snapshot>,
    left_out: std::sync::Mutex<Vec<Skipped>>,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the scan to stop soon.
    pub fn cancel(&self) {
        self.0
            .cancelled
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.0
            .snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Changes what [`snapshot`](Self::snapshot) returns. Keep `change` short.
    pub fn update(&self, change: impl FnOnce(&mut Snapshot)) {
        change(&mut self.0.snapshot.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Notes files as left out, and counts them in [`Snapshot::skipped`].
    pub fn leave_out(&self, files: impl IntoIterator<Item = Skipped>) {
        let count = {
            let mut left_out = self.0.left_out.lock().unwrap_or_else(|e| e.into_inner());
            left_out.extend(files);
            left_out.len()
        };
        self.update(|snapshot| snapshot.skipped = snapshot.skipped.max(count));
    }

    /// Reads the files left out so far. They are not in the snapshot: a folder
    /// kept in the cloud has thousands. Keep `read` short.
    pub fn left_out<T>(&self, read: impl FnOnce(&[Skipped]) -> T) -> T {
        read(&self.0.left_out.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Debug)]
pub enum ScanError {
    Cancelled,
    /// The folder itself could not be read.
    Root(std::io::Error),
}

/// Runs a scan to its end on this thread (and rayon's). Reads files only.
///
/// How files become groups:
///
/// 1. Files with the same bytes are one *set*, and are only looked at once from then on.
/// 2. [`MatchLevel::Resaved`]: sets that look the same are gathered around the best of
///    them (most pixels, then clearly more bytes), and each must match it in detail. A
///    chain of near matches (one frame of a slow time-lapse to the next) therefore never
///    grows into a group. When the others then turn out to be of two known
///    and different times, the best one could be a copy of either, and is left alone.
/// 3. [`MatchLevel::Similar`], only when asked for: groups and single files that look
///    alike are joined, and the whole becomes one similar group. A picture and its
///    re-save lose their safe group that way when a burst shot sits beside them. That is
///    on purpose: a file can be in one group only, and whoever asks for bursts picks
///    among all their pictures at once. At the other levels similar pictures are not
///    mentioned at all, and change nothing.
pub fn run_scan(options: &ScanOptions, progress: &Progress) -> Result<ScanReport, ScanError> {
    run(options, progress, Ffmpeg::find)
}

fn run(
    options: &ScanOptions,
    progress: &Progress,
    find_ffmpeg: fn() -> Option<Ffmpeg>,
) -> Result<ScanReport, ScanError> {
    progress.update(|s| s.stage = Stage::Listing);
    let Listing { mut files, skipped } =
        scan::list_media(options, progress).map_err(|error| match progress.is_cancelled() {
            true => ScanError::Cancelled,
            false => ScanError::Root(error),
        })?;
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let scan = Scan {
        infos: files.iter().map(|_| OnceLock::new()).collect(),
        meter: Meter::new(files.len(), progress),
        cancel: Cancel::of(progress),
        skipped: Mutex::new(skipped),
        files,
        progress,
    };
    scan.run(options, find_ffmpeg)
}

struct Scan<'a> {
    files: Vec<MediaFile>,
    infos: Vec<OnceLock<MediaInfo>>,
    skipped: Mutex<Vec<Skipped>>,
    meter: Meter<'a>,
    progress: &'a Progress,
    cancel: Cancel,
}

/// Files with the same bytes, by path. Often just one.
type Set = Vec<FileId>;

/// Sets that match, best first when they were matched by looks.
struct Found {
    sets: Vec<usize>,
    level: MatchLevel,
}

impl Scan<'_> {
    fn run(
        &self,
        options: &ScanOptions,
        find_ffmpeg: fn() -> Option<Ffmpeg>,
    ) -> Result<ScanReport, ScanError> {
        let by_looks = options.level >= MatchLevel::Resaved;
        let hashing = self.to_hash();
        // The bar goes by a rough guess of the time that everything takes.
        let hash_cost: f64 = hashing.iter().map(|&i| self.files[i].size as f64).sum();
        let look_cost: f64 = match by_looks {
            true => self.files.iter().map(look_cost).sum(),
            false => 0.0,
        };
        let is_video = |i: &FileId| self.files[*i].kind() == MediaKind::Video;
        let videos: Vec<FileId> = (0..self.files.len()).filter(is_video).collect();
        let ffmpeg = (by_looks && videos.len() > 1).then(find_ffmpeg).flatten();
        let clip_cost = match &ffmpeg {
            Some(_) => self.expected_clip_cost(&videos),
            None => 0.0,
        };
        self.check()?;
        // How many photos look like another is not known yet: say a sixth.
        let compare_cost = look_cost * COMPARING / 6.0;

        self.meter.start(
            Stage::Identical,
            hash_cost,
            look_cost + compare_cost + clip_cost,
        );
        if !by_looks {
            let mut alone = vec![true; self.files.len()];
            hashing.iter().for_each(|&i| alone[i] = false);
            self.meter.count((0..alone.len()).filter(|&i| alone[i]));
        }
        let sets = self.identical(&hashing)?;
        let mut found: Vec<Found> = Vec::new();
        let mut videos_need_ffmpeg = false;
        if by_looks {
            let of = |kind| -> Vec<usize> {
                (0..sets.len())
                    .filter(|&s| self.files[sets[s][0]].kind() == kind)
                    .collect()
            };
            let photos = of(MediaKind::Photo);
            self.meter
                .start(Stage::Photos, look_cost, compare_cost + clip_cost);
            found.extend(self.photos(&sets, &photos, options.level, clip_cost)?);
            let videos = of(MediaKind::Video);
            self.meter.start(Stage::Videos, clip_cost, 0.0);
            let (more, need) = self.videos(&sets, &videos, options.level, ffmpeg.as_ref())?;
            found.extend(more);
            videos_need_ffmpeg = need;
        }
        let mut taken = vec![false; sets.len()];
        found
            .iter()
            .flat_map(|f| &f.sets)
            .for_each(|&s| taken[s] = true);
        found.extend((0..sets.len()).filter(|&s| !taken[s]).map(|s| Found {
            sets: vec![s],
            level: MatchLevel::Identical,
        }));
        let groups = found
            .into_iter()
            .map(|f| Group {
                level: f.level,
                files: f.sets.iter().flat_map(|&s| &sets[s]).copied().collect(),
            })
            .collect();
        self.report(options, groups, videos_need_ffmpeg)
    }

    fn check(&self) -> Result<(), ScanError> {
        match self.progress.is_cancelled() {
            true => Err(ScanError::Cancelled),
            false => Ok(()),
        }
    }

    /// Notes a file as left out.
    fn skip(&self, file: FileId, reason: SkipReason) {
        let path = &self.files[file].path;
        let mut skipped = self.skipped.lock().unwrap_or_else(PoisonError::into_inner);
        if skipped.iter().any(|s| s.path == *path) {
            return;
        }
        let left_out = Skipped {
            path: path.clone(),
            reason,
        };
        skipped.push(left_out.clone());
        drop(skipped);
        self.progress.leave_out([left_out]);
    }

    /// Whether the file is still the one that was listed. Called before and after reading it.
    fn unchanged(&self, file: FileId) -> Result<(), SkipReason> {
        let listed = &self.files[file];
        let now = std::fs::metadata(&listed.path).map_err(|_| SkipReason::Unreadable)?;
        if scan::is_cloud_only(&now) {
            return Err(SkipReason::CloudOnly);
        }
        let same_time = match (listed.modified_ms, scan::modified_ms(&now)) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        };
        if now.len() == listed.size && same_time {
            Ok(())
        } else {
            Err(SkipReason::Unreadable)
        }
    }

    /// Runs `read` on a file that must not change meanwhile; notes it as skipped when it
    /// did, or could not be read. `None` on cancel too.
    fn read<T>(&self, file: FileId, read: impl FnOnce(&MediaFile) -> io::Result<T>) -> Option<T> {
        if self.progress.is_cancelled() {
            return None;
        }
        let result = self
            .unchanged(file)
            .and_then(|()| read(&self.files[file]).map_err(|_| SkipReason::Unreadable))
            .and_then(|value| self.unchanged(file).map(|()| value));
        self.meter.count([file]);
        match result {
            Ok(value) => Some(value),
            Err(_) if self.progress.is_cancelled() => None,
            Err(reason) => {
                self.skip(file, reason);
                None
            }
        }
    }

    fn info(&self, file: FileId) -> &MediaInfo {
        self.infos[file].get_or_init(|| {
            let file = &self.files[file];
            probe::probe(&file.path).unwrap_or_default()
        })
    }

    /// Files that share their size with another one.
    fn to_hash(&self) -> Vec<FileId> {
        let mut sizes: HashMap<u64, usize> = HashMap::new();
        for file in &self.files {
            *sizes.entry(file.size).or_default() += 1;
        }
        (0..self.files.len())
            .filter(|&i| sizes[&self.files[i].size] > 1)
            .collect()
    }

    /// Every readable file, gathered by content.
    fn identical(&self, hashing: &[FileId]) -> Result<Vec<Set>, ScanError> {
        // Large files are first told apart by a few pieces, as most of them differ there.
        let (large, small): (Vec<_>, Vec<_>) = hashing
            .iter()
            .partition(|&&i| self.files[i].size >= matching::PIECES_FROM);
        let pieces: Vec<_> = large
            .par_iter()
            .map(|&i| {
                self.meter.reading(&self.files[i]);
                (i, self.read(i, |f| matching::pieces_hash(&f.path)))
            })
            .collect();
        self.check()?;
        let mut alike: BTreeMap<(u64, [u8; 32]), Vec<FileId>> = BTreeMap::new();
        let mut gone = vec![false; self.files.len()];
        for (i, hash) in pieces {
            match hash {
                Some(hash) => alike.entry((self.files[i].size, hash)).or_default().push(i),
                None => gone[i] = true,
            }
        }
        let mut whole = small;
        for (_, files) in alike {
            if files.len() > 1 {
                whole.extend(files);
            } else {
                self.meter
                    .done(&self.files[files[0]], self.files[files[0]].size as f64);
            }
        }
        whole.sort_unstable();
        let hashes: Vec<_> = whole
            .par_iter()
            .map(|&i| {
                self.meter.reading(&self.files[i]);
                let hash = self.read(i, |f| matching::content_hash_or_stop(&f.path, &self.cancel));
                self.meter.done(&self.files[i], self.files[i].size as f64);
                (i, hash)
            })
            .collect();
        self.check()?;
        let mut sets: BTreeMap<FileId, Set> = BTreeMap::new();
        let mut first: HashMap<(u64, [u8; 32]), FileId> = HashMap::new();
        for (i, hash) in hashes {
            match hash {
                Some(hash) => {
                    let lead = *first.entry((self.files[i].size, hash)).or_insert(i);
                    sets.entry(lead).or_default().push(i);
                }
                None => gone[i] = true,
            }
        }
        let mut hashed = gone;
        sets.values().flatten().for_each(|&i| hashed[i] = true);
        for (i, &hashed) in hashed.iter().enumerate() {
            if !hashed {
                sets.insert(i, vec![i]);
            }
        }
        let sets: Vec<Set> = sets.into_values().collect();
        for set in &sets {
            self.show(set.len(), set[0], MatchLevel::Identical, &[]);
        }
        Ok(sets)
    }

    /// Shows a group on the scanning screen, in place of the ones it is made of.
    fn show(&self, copies: usize, file: FileId, level: MatchLevel, instead_of: &[FileId]) {
        if copies < 2 {
            return;
        }
        let preview = GroupPreview {
            path: self.files[file].path.clone(),
            copies,
            level,
        };
        self.progress.update(|s| {
            s.groups
                .retain(|g| !instead_of.iter().any(|&i| self.files[i].path == g.path));
            s.groups.push(preview);
        });
    }

    /// The groups among photos that look the same.
    fn photos(
        &self,
        sets: &[Set],
        photos: &[usize],
        level: MatchLevel,
        clip_cost: f64,
    ) -> Result<Vec<Found>, ScanError> {
        let prints: Vec<Option<Fingerprint>> = photos
            .par_iter()
            .map(|&s| {
                let file = sets[s][0];
                self.meter.reading(&self.files[file]);
                let mut print = None;
                self.read(file, |f| {
                    match fingerprint::photo_or_stop(&f.path, f.format, &self.cancel) {
                        Ok(done) => print = Some(done),
                        Err(FingerprintError::Unsupported) => {}
                        // Its copies are still copies; alone, it is worth a mention.
                        Err(FingerprintError::Unreadable(_)) if sets[s].len() > 1 => {}
                        Err(FingerprintError::Unreadable(error)) => {
                            return Err(io::Error::other(error));
                        }
                    }
                    Ok(())
                });
                for &file in &sets[s] {
                    self.meter
                        .done(&self.files[file], look_cost(&self.files[file]));
                }
                print
            })
            .collect();
        self.check()?;
        let pairs = matching::candidates(&prints, level, &self.cancel);
        self.check()?;
        let mut asked: Vec<usize> = pairs.iter().flat_map(|&(a, b, _)| [a, b]).collect();
        asked.sort_unstable();
        asked.dedup();
        asked.par_iter().for_each(|&i| {
            if !self.progress.is_cancelled() {
                self.info(sets[photos[i]][0]);
            }
        });
        self.check()?;
        let info = |i: usize| self.info(sets[photos[i]][0]);
        let links: Vec<Link> = pairs
            .into_iter()
            .filter_map(|(a, b, look)| {
                let two_shots = matching::two_shots(info(a), info(b));
                Some(Link {
                    a,
                    b,
                    level: matching::with_times(look, info(a), info(b), two_shots)?,
                    distance: matching::distance(prints[a].as_ref()?, prints[b].as_ref()?),
                })
            })
            .collect();
        let shelf: Shelf<usize, Picture> = Shelf::new(256 << 20);
        let look = |i: usize| -> Option<Arc<Picture>> {
            shelf.get(i, Picture::bytes, || {
                let mut picture = None;
                self.read(sets[photos[i]][0], |f| {
                    picture = Picture::load(&f.path, f.format, &self.cancel).ok();
                    Ok(())
                });
                picture
            })
        };
        let confirm = |best: usize, others: &[usize]| -> Vec<usize> {
            let Some(best) = look(best) else {
                return Vec::new();
            };
            let same = |&i: &usize| {
                !self.progress.is_cancelled()
                    && look(i).is_some_and(|other| matching::same_picture(&best, &other))
            };
            others.par_iter().copied().filter(same).collect()
        };
        let best = |i: usize| {
            let size = prints[i].as_ref().map_or((0, 0), |p| p.size);
            u64::from(size.0) * u64::from(size.1)
        };
        let compare_cost = |i: usize| look_cost(&self.files[sets[photos[i]][0]]) * COMPARING;
        let looks = Looks {
            pixels: &best,
            same: &confirm,
            two_shots: matching::two_shots,
            stage: Stage::Photos,
            cost: &compare_cost,
            cost_after: clip_cost,
        };
        self.gather(sets, photos, links, level, &looks)
    }

    /// The work of reading the videos that are about as long as another, by their headers.
    fn expected_clip_cost(&self, videos: &[FileId]) -> f64 {
        let length = |&i: &FileId| {
            let stop = self.progress.is_cancelled();
            (!stop).then(|| (self.info(i).duration_ms.unwrap_or(0), i))
        };
        let mut lengths: Vec<(u64, FileId)> = videos.par_iter().filter_map(length).collect();
        lengths.sort_unstable();
        // Those of unknown length may all have to be read.
        let unknown = lengths.partition_point(|l| l.0 == 0);
        let read = matching::readings(&matching::about_as_long(&lengths[unknown..]));
        let read = read.iter().map(|r| r.0);
        let files = read.chain(lengths[..unknown].iter().map(|l| l.1));
        files.map(|i| clip_cost(self.info(i))).sum()
    }

    /// The groups among videos that look the same, and whether ffmpeg was missed.
    fn videos(
        &self,
        sets: &[Set],
        videos: &[usize],
        level: MatchLevel,
        ffmpeg: Option<&Ffmpeg>,
    ) -> Result<(Vec<Found>, bool), ScanError> {
        if videos.len() < 2 {
            self.meter.count(videos.iter().map(|&s| sets[s][0]));
            return Ok((Vec::new(), false));
        }
        let mut lengths: Vec<(u64, usize)> = videos
            .par_iter()
            .enumerate()
            .filter_map(|(i, &s)| {
                if self.progress.is_cancelled() {
                    return None;
                }
                let file = sets[s][0];
                let length = self.info(file).duration_ms.or_else(|| {
                    let path = &self.files[file].path;
                    match ffmpeg {
                        Some(ffmpeg) => ffmpeg.duration_ms(path, &self.cancel),
                        // Unknown, so it could be as long as any other.
                        None => Some(0),
                    }
                });
                length.map(|ms| (ms, i))
            })
            .collect();
        self.check()?;
        lengths.sort_unstable();
        let pairs = matching::about_as_long(&lengths);
        let Some(ffmpeg) = ffmpeg else {
            let unknown = lengths.len() > 1 && lengths[0].0 == 0;
            return Ok((Vec::new(), unknown || !pairs.is_empty()));
        };
        // Both of a pair are read at the same moments, or they would show different frames.
        let moments: HashMap<(usize, usize), u64> =
            pairs.iter().map(|p| ((p.a, p.b), p.length_ms)).collect();
        let readings = matching::readings(&pairs);
        let is_alone = |i: &usize| readings.binary_search_by_key(i, |r| r.0).is_err();
        let alone = (0..videos.len()).filter(is_alone);
        self.meter.count(alone.map(|i| sets[videos[i]][0]));
        let shelf: Shelf<(usize, u64), Clip> = Shelf::new(384 << 20);
        let look = |i: usize, ms: u64| -> Option<Arc<Clip>> {
            shelf.get((i, ms), Clip::bytes, || {
                let mut clip = None;
                self.read(sets[videos[i]][0], |f| {
                    clip = ffmpeg.clip(&f.path, ms, &self.cancel).ok();
                    Ok(())
                });
                clip
            })
        };
        let cost = |i: usize| clip_cost(self.info(sets[videos[i]][0]));
        self.meter.expect(readings.iter().map(|r| cost(r.0)).sum());
        let prints: HashMap<(usize, u64), Vec<Vec<Fingerprint>>> = readings
            .into_par_iter()
            .filter_map(|(i, ms)| {
                let file = &self.files[sets[videos[i]][0]];
                self.meter.reading(file);
                let clip = look(i, ms);
                self.meter.done(file, cost(i));
                Some(((i, ms), video::fingerprints(&*clip?)))
            })
            .collect();
        self.check()?;
        let info = |i: usize| self.info(sets[videos[i]][0]);
        let links: Vec<Link> = pairs
            .iter()
            .filter_map(|p| {
                let look = |i| prints.get(&(i, p.length_ms));
                let (x, y) = matching::matching_frames(look(p.a)?, look(p.b)?);
                let apart = x.iter().zip(&y).map(|(x, y)| matching::distance(x, y));
                Some(Link {
                    a: p.a,
                    b: p.b,
                    level: matching::compare_videos((&x, info(p.a)), (&y, info(p.b)))?,
                    distance: apart.sum(),
                })
            })
            .collect();
        let confirm = |best: usize, others: &[usize]| -> Vec<usize> {
            let same = |&i: &usize| {
                let Some(&ms) = moments.get(&(best.min(i), best.max(i))) else {
                    return false;
                };
                match (look(best, ms), look(i, ms)) {
                    (Some(best), Some(other)) => matching::same_clip(&best, &other),
                    _ => false,
                }
            };
            others.iter().copied().filter(same).collect()
        };
        let best = |i: usize| self.info(sets[videos[i]][0]).pixels().unwrap_or(0);
        let looks = Looks {
            pixels: &best,
            same: &confirm,
            two_shots: matching::two_takes,
            stage: Stage::Videos,
            // They are kept from when they were read.
            cost: &|_| 1.0,
            cost_after: 0.0,
        };
        let found = self.gather(sets, videos, links, level, &looks)?;
        Ok((found, false))
    }

    /// Makes groups from links between `members` (indices into `sets`).
    fn gather(
        &self,
        sets: &[Set],
        members: &[usize],
        mut links: Vec<Link>,
        level: MatchLevel,
        looks: &Looks,
    ) -> Result<Vec<Found>, ScanError> {
        links.sort_unstable_by_key(|l| (l.a, l.b));
        let file = |i: usize| &self.files[sets[members[i]][0]];
        let mut near: Vec<Vec<(u32, usize)>> = vec![Vec::new(); members.len()];
        for link in links.iter().filter(|l| l.level == MatchLevel::Resaved) {
            near[link.a].push((link.distance, link.b));
            near[link.b].push((link.distance, link.a));
        }
        let islands = islands(members.len(), &near);
        let linked = islands.iter().flatten();
        let cost = linked.map(|&i| (looks.cost)(i)).sum();
        self.meter.start(looks.stage, cost, looks.cost_after);
        let groups: Vec<Vec<usize>> = islands
            .par_iter()
            .flat_map_iter(|island| {
                // The best copy first: detail is compared at the smaller size of the two.
                // Files within 3 % of one size count as equal and stay in order of path, so
                // that a thousand frames are not read again and again for each other.
                let mut order = island.clone();
                order.sort_unstable_by_key(|&i| {
                    let size = ((file(i).size.max(1) as f64).ln() * 32.0) as u32;
                    (std::cmp::Reverse(((looks.pixels)(i), size)), i)
                });
                let mut free: HashMap<usize, bool> = order.iter().map(|&i| (i, true)).collect();
                let mut groups = Vec::new();
                for &hub in &order {
                    if self.progress.is_cancelled() {
                        break;
                    }
                    self.meter.done(file(hub), (looks.cost)(hub));
                    if !std::mem::replace(free.get_mut(&hub).expect("in the island"), false) {
                        continue;
                    }
                    let mut others: Vec<_> =
                        near[hub].iter().filter(|(_, i)| free[i]).copied().collect();
                    others.sort_unstable();
                    // A real copy is among the nearest. In a folder of a thousand frames
                    // of one film, comparing all with all in detail would take hours.
                    let mut asked = [0; 2];
                    others.retain(|&(_, i)| {
                        let as_large = (looks.pixels)(i) == (looks.pixels)(hub);
                        asked[usize::from(as_large)] += 1;
                        asked[usize::from(as_large)] <= matching::MOST_COPIES
                    });
                    let others: Vec<usize> = others.into_iter().map(|(_, i)| i).collect();
                    if others.is_empty() {
                        continue;
                    }
                    let mut group = (looks.same)(hub, &others);
                    if group.is_empty() {
                        continue;
                    }
                    group.insert(0, hub);
                    let infos = || group.iter().map(|&i| self.info(sets[members[i]][0]));
                    if infos().any(|a| infos().any(|b| (looks.two_shots)(a, b))) {
                        // The others may still have copies among themselves.
                        continue;
                    }
                    group.iter().for_each(|&i| {
                        free.insert(i, false);
                    });
                    let files: Vec<FileId> = group.iter().map(|&i| sets[members[i]][0]).collect();
                    let copies = group.iter().map(|&i| sets[members[i]].len()).sum();
                    self.show(copies, files[0], MatchLevel::Resaved, &files);
                    groups.push(group);
                }
                groups
            })
            .collect();
        self.check()?;
        let mut found: Vec<Found> = Vec::new();
        if level < MatchLevel::Similar {
            found.extend(groups.into_iter().map(|group| Found {
                sets: group.iter().map(|&i| members[i]).collect(),
                level: MatchLevel::Resaved,
            }));
            return Ok(found);
        }
        // Each safe group or single picture is now one node.
        let mut node = vec![usize::MAX; members.len()];
        let mut nodes = groups;
        for (n, group) in nodes.iter().enumerate() {
            group.iter().for_each(|&i| node[i] = n);
        }
        for (i, node) in node.iter_mut().enumerate() {
            if *node == usize::MAX {
                *node = nodes.len();
                nodes.push(vec![i]);
            }
        }
        let mut near: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
        for link in &links {
            let (a, b) = (node[link.a], node[link.b]);
            if a != b {
                near[a].push(b);
                near[b].push(a);
            }
        }
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        let first = |n: usize| nodes[n].iter().min().copied();
        order.sort_unstable_by_key(|&n| first(n));
        let mut free = vec![true; nodes.len()];
        for hub in order {
            if !std::mem::replace(&mut free[hub], false) {
                continue;
            }
            // Around one picture again, not along a chain: all of a holiday's beach
            // pictures would end up in one group.
            let mut group = nodes[hub].clone();
            let mut level = MatchLevel::Resaved;
            for &n in &near[hub] {
                if std::mem::replace(&mut free[n], false) {
                    group.extend(&nodes[n]);
                    level = MatchLevel::Similar;
                }
            }
            if group.len() > 1 {
                let sets_in: Vec<usize> = group.iter().map(|&i| members[i]).collect();
                if level == MatchLevel::Similar {
                    let files: Vec<FileId> = sets_in.iter().map(|&s| sets[s][0]).collect();
                    let copies = sets_in.iter().map(|&s| sets[s].len()).sum();
                    self.show(copies, files[0], level, &files);
                }
                found.push(Found {
                    sets: sets_in,
                    level,
                });
            }
        }
        Ok(found)
    }

    /// Drops what changed since, and puts files and groups in their final order.
    fn report(
        &self,
        options: &ScanOptions,
        mut groups: Vec<Group>,
        videos_need_ffmpeg: bool,
    ) -> Result<ScanReport, ScanError> {
        groups.retain(|g| g.files.len() > 1);
        let kept: Vec<(FileId, MediaInfo)> = groups
            .par_iter()
            .flat_map_iter(|g| g.files.iter().copied())
            .filter_map(|i| {
                let info = self.info(i).clone();
                match self.unchanged(i) {
                    Ok(()) => Some((i, info)),
                    Err(reason) => {
                        self.skip(i, reason);
                        None
                    }
                }
            })
            .collect();
        self.check()?;
        let kept: BTreeMap<FileId, MediaInfo> = kept.into_iter().collect();
        for group in &mut groups {
            group.files.retain(|i| kept.contains_key(i));
            group.files.sort_unstable();
        }
        groups.retain(|g| g.files.len() > 1);
        groups.sort_unstable_by_key(|g| g.files[0]);
        // Ids so far count every file listed, in path order; the report holds only some.
        let mut used: Vec<FileId> = groups
            .iter()
            .flat_map(|g| g.files.iter().copied())
            .collect();
        used.sort_unstable();
        for id in groups.iter_mut().flat_map(|g| &mut g.files) {
            *id = used.binary_search(id).unwrap_or_default();
        }
        let files = used
            .iter()
            .map(|&i| MediaFile {
                info: kept[&i].clone(),
                ..self.files[i].clone()
            })
            .collect();
        let mut skipped =
            std::mem::take(&mut *self.skipped.lock().unwrap_or_else(PoisonError::into_inner));
        skipped.sort_by(|a, b| a.path.cmp(&b.path));
        self.progress.update(|s| {
            s.stage = Stage::Done;
            s.done = s.total;
            s.share = 1.0;
            s.current = None;
        });
        Ok(ScanReport {
            root: options.root.clone(),
            files,
            groups,
            scanned: self.files.len(),
            skipped,
            videos_need_ffmpeg,
        })
    }
}

/// How the members of a kind, by number, are told apart.
struct Looks<'a> {
    pixels: &'a (dyn Fn(usize) -> u64 + Sync),
    /// Which of some others are the same as the first one, seen in detail.
    same: &'a (dyn Fn(usize, &[usize]) -> Vec<usize> + Sync),
    two_shots: fn(&MediaInfo, &MediaInfo) -> bool,
    stage: Stage,
    /// The work of comparing one, and all the work that comes after this.
    cost: &'a (dyn Fn(usize) -> f64 + Sync),
    cost_after: f64,
}

/// Two members that may belong together.
struct Link {
    a: usize,
    b: usize,
    level: MatchLevel,
    distance: u32,
}

/// Members linked to each other directly or through others, two or more, in order.
fn islands(count: usize, near: &[Vec<(u32, usize)>]) -> Vec<Vec<usize>> {
    let mut seen = vec![false; count];
    let mut islands = Vec::new();
    for start in 0..count {
        if seen[start] || near[start].is_empty() {
            continue;
        }
        seen[start] = true;
        let mut island = vec![start];
        let mut next = 0;
        while next < island.len() {
            for &(_, i) in &near[island[next]] {
                if !std::mem::replace(&mut seen[i], true) {
                    island.push(i);
                }
            }
            next += 1;
        }
        island.sort_unstable();
        islands.push(island);
    }
    islands
}

/// Keeps the last few large things made, up to a number of bytes.
struct Shelf<K, T> {
    room: usize,
    kept: Mutex<Kept<K, T>>,
}

struct Kept<K, T> {
    items: HashMap<K, (Arc<T>, usize)>,
    order: VecDeque<K>,
    bytes: usize,
}

impl<K: Copy + Eq + Hash, T> Shelf<K, T> {
    fn new(room: usize) -> Self {
        Self {
            room,
            kept: Mutex::new(Kept {
                items: HashMap::new(),
                order: VecDeque::new(),
                bytes: 0,
            }),
        }
    }

    /// The thing with this key, made now if it is not on the shelf.
    fn get(
        &self,
        key: K,
        bytes: impl Fn(&T) -> usize,
        make: impl FnOnce() -> Option<T>,
    ) -> Option<Arc<T>> {
        let lock = || self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((item, _)) = lock().items.get(&key) {
            return Some(item.clone());
        }
        let item = Arc::new(make()?);
        let size = bytes(&item);
        let mut kept = lock();
        if kept.items.insert(key, (item.clone(), size)).is_none() {
            kept.order.push_back(key);
            kept.bytes += size;
        }
        while kept.bytes > self.room
            && let Some(old) = kept.order.pop_front()
        {
            if let Some((_, size)) = kept.items.remove(&old) {
                kept.bytes -= size;
            }
        }
        Some(item)
    }
}

/// Turns work of very different kinds into one bar that only moves forward.
struct Meter<'a> {
    progress: &'a Progress,
    /// Which files count as read.
    read: Mutex<Vec<bool>>,
    /// Where the running step starts and ends (parts of the whole), and its work.
    stage: Mutex<(f64, f64, f64)>,
    /// Work done in the running step, in thousandths of a unit.
    work: AtomicU64,
}

const RECENT: usize = 8;

/// By how many times it takes longer to compare a photo in detail than to look at it.
const COMPARING: f64 = 3.0;

impl<'a> Meter<'a> {
    fn new(total: usize, progress: &'a Progress) -> Self {
        progress.update(|s| s.total = total);
        Self {
            progress,
            read: Mutex::new(vec![false; total]),
            stage: Mutex::new((0.0, 0.0, 1.0)),
            work: AtomicU64::new(0),
        }
    }

    /// Starts a step with this much work, of a scan with this much left `after` it.
    fn start(&self, stage: Stage, work: f64, after: f64) {
        let mut now = self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        let work = work.max(1e-9);
        let left = 1.0 - now.1;
        *now = (now.1, now.1 + left * work / (work + after), work);
        self.work.store(0, Ordering::Relaxed);
        let from = now.0 as f32;
        self.progress.update(|s| {
            s.stage = stage;
            s.share = s.share.max(from.min(1.0));
        });
    }

    /// Counts files as read, each once.
    fn count(&self, files: impl IntoIterator<Item = FileId>) {
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        let new = files
            .into_iter()
            .filter(|&file| !std::mem::replace(&mut read[file], true));
        let new = new.count();
        self.progress.update(|s| s.done += new);
    }

    /// Corrects the work the running step holds, once it is known.
    fn expect(&self, work: f64) {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner).2 = work.max(1e-9);
    }

    fn reading(&self, file: &MediaFile) {
        self.progress.update(|s| s.current = Some(file.rel.clone()));
    }

    fn done(&self, file: &MediaFile, work: f64) {
        let so_far = self.add(work);
        let all = self.stage.lock().unwrap_or_else(PoisonError::into_inner).2;
        self.show(file, (so_far / all).min(1.0));
    }

    fn add(&self, work: f64) -> f64 {
        let work = (work * 1000.0) as u64;
        (self.work.fetch_add(work, Ordering::Relaxed) + work) as f64 / 1000.0
    }

    /// Moves the bar to `part` of the running stage.
    fn show(&self, file: &MediaFile, part: f64) {
        let (from, to, _) = *self.stage.lock().unwrap_or_else(PoisonError::into_inner);
        let share = (from + (to - from) * part) as f32;
        self.progress.update(|s| {
            s.share = s.share.max(share.min(1.0));
            if s.recent.last() != Some(&file.rel) {
                s.recent.push(file.rel.clone());
                if s.recent.len() > RECENT {
                    s.recent.remove(0);
                }
            }
        });
    }
}

/// Roughly how long decoding a photo takes, in bytes hashed in the same time.
fn look_cost(file: &MediaFile) -> f64 {
    let per_byte = match file.format {
        Format::Heic => 200.0,
        Format::Avif => 300.0,
        Format::Webp => 100.0,
        Format::Png | Format::Gif => 30.0,
        Format::Jpeg => 12.0,
        Format::Tiff | Format::Bmp => 3.0,
        // Never decoded here.
        _ => return 0.0,
    };
    1e7 + file.size as f64 * per_byte
}

/// The same for the frames and sound of a video: ten runs of ffmpeg, each of which goes
/// through up to a few seconds of film to get to its place.
fn clip_cost(info: &MediaInfo) -> f64 {
    5e8 + 500.0 * info.pixels().unwrap_or(2_000_000) as f64
}

#[cfg(test)]
mod tests;
