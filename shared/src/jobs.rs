//! What the host's service and the workspace's adapter keep alike of the bots' jobs: the copy of a bot's jobs the service lays in the
//! bot's home (agents botjobs.rs `COPY`) and the adapter reads for the bot (agentd botrequests.rs `list_jobs`). One number for both:
//! the adapter reads the copy up to it, the service keeps the copy within it.

/// The copy of a bot's jobs is read up to so many bytes, and is kept within them.
pub const COPY_MAX: u64 = 256 * 1024;
/// A job's text in the copy is at most so many characters: a longer one is cut there (`cut`) — the run of the job brings it whole.
pub const COPY_TEXT_MAX: usize = 500;
