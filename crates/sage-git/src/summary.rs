//! Branch and change count for each repository of a folder-of-repositories
//! list. One porcelain status per repository through the bounded Git runner,
//! with at most `MAX_CONCURRENT_SUMMARIES` in flight.
