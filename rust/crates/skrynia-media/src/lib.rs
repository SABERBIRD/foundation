//! Videos that open in Скриня.
//!
//! The user's requirement of 2026-12-12: .mov files must open. No own decoder is written. The web view plays
//! H.264 video with AAC sound when the file is served as `video/mp4`, whatever its container says, so most
//! camera and older phone MOV files play as they are. The rest (HEVC from iPhones, ProRes, PCM sound,
//! AVI, MKV…) get a playback copy in the cache, made by ffmpeg in a low-priority background job:
//!
//! - [`playback::decide`] says what a file needs, from its tracks (read from the container's atoms by
//!   `skrynia_import::media`, without decoding anything);
//! - [`playback::run_queue`] makes the copies, one file at a time, through the task queue and the single
//!   writer, so the interface never waits on it; it can be stopped at any moment;
//! - [`playback::serve`] tells the interface what to play now, and [`playback::hurry`] moves a video the
//!   user has just opened to the front of the queue.
//!
//! The original file is never changed. The copy can be rebuilt and is not backed up.
//!
//! ffmpeg is never downloaded here. It is placed in `<data>/інструменти` by the explicit setup step
//! ([`tools::Tools::locate`]); without it the copies wait in the queue, and videos that play as they are
//! still play.
//!
//! [`frames::sample`] takes still frames from a video (through the same ffmpeg) for the jobs that look at
//! pictures: faces and text in video frames.

pub mod audio;
pub mod frames;
pub mod playback;
pub mod tools;
