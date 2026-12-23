//! Peak heap use of compaction on input made of very many short lines.
//!
//! A line-based view must not hold one slice per input line: 16 MiB of one-byte
//! lines would need 16 bytes per line (256 MiB) for the slices alone.
use nikyu_core::{Format, Policy, Tokenizer, compact};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct PeakTracking;

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator; only sizes are counted.
unsafe impl GlobalAlloc for PeakTracking {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller upholds the GlobalAlloc contract for this layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let now = CURRENT.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(now, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr was returned by alloc above with the same layout.
        unsafe { System.dealloc(ptr, layout) };
        CURRENT.fetch_sub(layout.size(), Ordering::SeqCst);
    }
}

#[global_allocator]
static ALLOCATOR: PeakTracking = PeakTracking;

const HANDLE: &str = "0123456789abcdef0123456789abcdef";

/// The only test in this binary, so no other test allocates concurrently.
#[test]
fn many_short_lines_need_memory_proportional_to_the_input_not_to_the_line_count() {
    // 2 MiB of two-byte lines: 1 Mi lines that no filter removes.
    let input = "a\nb\n".repeat(512 * 1024);
    let policy = Policy::default();
    for format in [
        Format::Logs,
        Format::Pytest,
        Format::Vitest,
        Format::Ruff,
        Format::GitStatus,
        Format::Cargo,
        Format::GitDiff,
        Format::GitLog,
        Format::Trace,
        Format::Npm,
        Format::Pip,
        Format::Dotnet,
        Format::Pnpm,
        Format::Yarn,
        Format::Bun,
        Format::Tsc,
        Format::Eslint,
        Format::Mypy,
        Format::GoTest,
        Format::NodeTest,
        Format::Unittest,
        Format::CargoTree,
        Format::NpmLs,
        Format::PnpmLs,
        Format::PipList,
        Format::PipFreeze,
        Format::GoList,
        Format::UvTree,
        Format::GitLsFiles,
        Format::GitBranch,
        Format::GitTag,
        Format::GitStashList,
        Format::GitReflog,
        Format::GitSubmoduleStatus,
        Format::GitWorktreeList,
        Format::GitRemote,
        Format::GitShortlog,
        Format::GitLsTree,
        Format::GitShowRef,
        Format::GitLsRemote,
        Format::GitForEachRef,
    ] {
        let base = CURRENT.load(Ordering::SeqCst);
        PEAK.store(base, Ordering::SeqCst);
        let result = compact(&input, format, Tokenizer::Estimate, HANDLE, &policy);
        let peak = PEAK.load(Ordering::SeqCst) - base;
        assert_eq!(result.content, input);
        drop(result);
        eprintln!(
            "{format:?}: peak {peak} bytes for {} input bytes ({:.2}x)",
            input.len(),
            peak as f64 / input.len() as f64
        );
        assert!(
            peak <= 4 * input.len(),
            "{format:?}: peak {peak} bytes for {} input bytes",
            input.len()
        );
    }
}
