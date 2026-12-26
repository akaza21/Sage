use std::{
    fs,
    os::windows::io::AsRawHandle,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::Threading::{
        GetProcessTimes, INFINITE, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, WaitForSingleObject,
    },
};

use crate::process::{
    ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec, PlatformSupervisor,
    RequiredContainment, TreeCapacityPool, TreeExit,
};
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sage_process::handle::NativeHandle;
use sage_project::ProjectRootAuthority;

const JOB_PROCESSES: u32 = 3;
const HELPER: &str = "process::windows::descendant_settlement_tests::non_app_server_child";

fn job_holds(job: HANDLE, process: HANDLE) -> bool {
    let mut member = 0;
    assert_ne!(
        // SAFETY: the test and the supervisor retain both handles.
        unsafe {
            windows_sys::Win32::System::JobObjects::IsProcessInJob(process, job, &mut member)
        },
        0
    );
    member != 0
}

fn membership_snapshot(job: HANDLE) -> (u32, u32) {
    use windows_sys::Win32::System::JobObjects::{
        JobObjectBasicProcessIdList, QueryInformationJobObject,
    };
    #[repr(C)]
    struct Snapshot {
        assigned: u32,
        returned: u32,
        ids: [usize; 33],
    }
    let mut snapshot = Snapshot {
        assigned: 0,
        returned: 0,
        ids: [0; 33],
    };
    assert_ne!(
        // SAFETY: repr(C) header and bounded 33-entry storage match the variable-length API structure.
        unsafe {
            QueryInformationJobObject(
                job,
                JobObjectBasicProcessIdList,
                (&raw mut snapshot).cast(),
                std::mem::size_of_val(&snapshot) as u32,
                std::ptr::null_mut(),
            )
        },
        0
    );
    (snapshot.assigned, snapshot.returned)
}

fn creation_identity(handle: HANDLE) -> u64 {
    let (mut creation, mut exit, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    assert_ne!(
        // SAFETY: callers retain query-capable handles; all outputs are writable.
        unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) },
        0
    );
    (u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime)
}

#[test]
#[ignore = "subprocess helper invoked only by the retained-handle diagnostic"]
fn non_app_server_child() {
    match std::env::var("SAGE_SETTLEMENT_MODE")
        .unwrap_or_default()
        .as_str()
    {
        "sleep" => {
            thread::sleep(Duration::from_secs(30));
            return;
        }
        "success" => {}
        _ => return, // A direct `cargo test -- --ignored` invocation is a no-op.
    }
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", HELPER, "--ignored", "--nocapture"])
        .env("SAGE_SETTLEMENT_MODE", "sleep")
        .spawn()
        .unwrap();
    fs::write(
        "descendant.receipt.tmp",
        format!(
            "{} {}",
            child.id(),
            creation_identity(child.as_raw_handle())
        ),
    )
    .unwrap();
    fs::rename("descendant.receipt.tmp", "descendant.receipt").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::path::Path::new("release-root").exists() {
        assert!(
            Instant::now() < deadline,
            "parent must retain and verify the child before root exit"
        );
        thread::sleep(Duration::from_millis(1));
    }
    println!("1.2.3");
    std::process::exit(0);
}

#[test]
fn a_tree_with_a_live_descendant_is_not_at_zero_until_its_job_is_empty() {
    let directory = std::env::temp_dir().join(format!("sage-settlement-{}", Uuid::new_v4()));
    fs::create_dir(&directory).unwrap();
    let path = std::env::current_exe().unwrap().canonicalize().unwrap();
    let contents = fs::read(&path).unwrap();
    let spec = LaunchSpec::new(
        Uuid::nil(),
        901,
        ArtifactExpectation::new(
            Uuid::nil(),
            path,
            Sha256::digest(&contents).into(),
            contents.len() as u64,
        )
        .unwrap(),
        BoundedOsArgs::new(
            ["--exact", HELPER, "--ignored", "--nocapture"]
                .into_iter()
                .map(Into::into)
                .collect(),
        )
        .unwrap(),
        BoundedEnvironment::new(vec![("SAGE_SETTLEMENT_MODE".into(), "success".into())]).unwrap(),
        ProjectRootAuthority::for_test(
            SageProjectId::parse("project-settlement").unwrap(),
            ProjectGeneration::ZERO,
            SageRootId::parse("root-settlement").unwrap(),
            &directory,
        )
        .unwrap(),
        RequiredContainment::EnforcedTree,
    );
    let pool = TreeCapacityPool::live();
    let tree =
        PlatformSupervisor::launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap())
            .unwrap();
    let (mut stdin, mut stdout, control) = tree.into_parts();
    stdin.close();
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let mut chunk = [0_u8; 256];
        loop {
            let read = stdout.read(&mut chunk).unwrap();
            if read == 0 {
                return output;
            }
            output.extend_from_slice(&chunk[..read]);
            assert!(output.len() <= 4096);
        }
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let receipt = loop {
        if let Ok(receipt) = fs::read_to_string(directory.join("descendant.receipt")) {
            break receipt;
        }
        assert!(Instant::now() < deadline, "bounded descendant readiness");
        thread::sleep(Duration::from_millis(1));
    };
    let receipt: Vec<u64> = receipt
        .split_whitespace()
        .map(|v| v.parse().unwrap())
        .collect();
    // SAFETY: the opened handle is new and owned only by this wrapper.
    let descendant = unsafe {
        NativeHandle::new(OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            receipt[0] as u32,
        ))
    }
    .unwrap();
    let creation = creation_identity(descendant.raw());
    assert_eq!(
        creation, receipt[1],
        "must match the creator's exact child identity"
    );
    assert!(
        job_holds(control.0.root.job.raw(), descendant.raw()),
        "child must be in this exact Job"
    );
    assert_eq!(
        // SAFETY: `descendant` owns a live handle opened with `PROCESS_SYNCHRONIZE`.
        unsafe { WaitForSingleObject(descendant.raw(), 0) },
        WAIT_TIMEOUT
    );
    assert_eq!(
        control
            .0
            .root
            .job
            .active_processes(JOB_PROCESSES + 32)
            .unwrap(),
        JOB_PROCESSES
    );
    assert_eq!(control.0.root.job.total_processes().unwrap(), JOB_PROCESSES);
    assert_eq!(
        control.wait_zero_before(Instant::now()).err(),
        Some(sage_process::error::LaunchError::Deadline)
    );
    assert_ne!(pool.usage(), (0, 0));
    fs::write(directory.join("release-root"), b"release").unwrap();
    assert_eq!(
        control.wait_root_exit().unwrap(),
        TreeExit::Exited { code: Some(0) }
    );
    let (exit, token) = control.wait_zero().unwrap();
    assert_eq!(token.runtime_epoch(), spec.runtime_epoch);
    assert!(control.root_has_exited());
    assert_eq!(control.0.stderr.wait_until(Instant::now()), Ok(()));
    let job = &control.0.root.job;
    let membership = membership_snapshot(job.raw());
    let active = control
        .0
        .root
        .job
        .active_processes(JOB_PROCESSES + 32)
        .unwrap();
    let total = control.0.root.job.total_processes().unwrap();
    let usage = pool.usage();
    // SAFETY: `descendant` owns a live handle opened with `PROCESS_SYNCHRONIZE`.
    let cleanup_wait = unsafe { WaitForSingleObject(descendant.raw(), INFINITE) };
    assert_eq!(cleanup_wait, WAIT_OBJECT_0);
    let output = reader.join().unwrap();
    assert!(String::from_utf8_lossy(&output).contains("1.2.3"));
    drop(control);
    drop(stdin);
    drop(descendant);
    fs::remove_dir_all(directory).unwrap();
    assert_eq!(exit, TreeExit::Exited { code: Some(0) });
    assert_eq!(usage, (0, 0));
    assert_eq!(active, 0);
    assert_eq!(total, JOB_PROCESSES);
    assert_eq!(membership, (0, 0));
}
