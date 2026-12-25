use super::*;
pub(super) fn wait<T>(job: &mut VideoJob<T>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(r) = job.try_result()? {
            return Ok(r);
        }
        if Instant::now() >= deadline {
            job.cancel();
            return Err(VideoError::Timeout);
        }
        thread::sleep(Duration::from_millis(5));
    }
}
pub(super) fn service() -> VideoService {
    service_limits(VideoLimits::default())
}
fn service_limits(limits: VideoLimits) -> VideoService {
    let paths = ToolPaths::new(crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap(), crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFPROBE").unwrap())
        .unwrap();
    let mut opening = VideoService::begin_open(ServiceConfig::new(paths, std::env::temp_dir(), limits).unwrap()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(s) = opening.try_result().unwrap() {
            return s;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn compositing_is_linear_and_preserves_opaque_bytes() {
    let mut out = [0; 9];
    composite(&[17, 31, 255, 255, 255, 0, 0, 0, 255, 255, 255, 128], &mut out, [0, 0, 0]).unwrap();
    assert_eq!(out.get(..6), Some([17, 31, 255, 0, 0, 0].as_slice()));
    assert_eq!(out.get(6), Some(&188));
}
#[test]
fn quota_exact_and_one_short_release() {
    let b = Arc::new(Budget { used: Mutex::new(Usage::default()), limits: VideoLimits::default().lower_retained(8).unwrap() });
    let a = b.reserve(Usage { bytes: 8, ..Usage::default() }).unwrap();
    assert!(b.reserve(Usage { bytes: 1, ..Usage::default() }).is_err());
    drop(a);
    assert_eq!(b.used.lock().unwrap().bytes, 0);
}
#[test]
#[ignore = "requires explicitly configured user-installed tools; no download"]
fn actual_render_decode_scrub_and_cleanup() {
    let service = service();
    let spec = RenderSpec::new(16, 16, (1, 1), 3, [0, 0, 0]).unwrap();
    let (mut sender, mut job) = service.render(spec).unwrap();
    let send_deadline = Instant::now() + Duration::from_secs(10);
    for (i, rgb) in [[255, 0, 0], [0, 255, 0], [0, 0, 255]].into_iter().enumerate() {
        let rgba: Vec<u8> = std::iter::repeat_n([rgb[0], rgb[1], rgb[2], 255], 256).flatten().collect();
        let mut packet = FramePacket { index: u32::try_from(i).unwrap(), rgba: Arc::from(rgba) };
        loop {
            assert!(Instant::now() < send_deadline, "bounded send deadline");
            match sender.try_send(packet) {
                Ok(()) => break,
                Err(e) if e.error == VideoError::Busy => {
                    packet = e.packet;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("frame send failed: {}", e.error),
            }
        }
    }
    loop {
        assert!(Instant::now() < send_deadline, "bounded finish deadline");
        match sender.finish() {
            Ok(()) => break,
            Err(s) => {
                sender = s;
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
    let artifact = wait(&mut job).unwrap();
    assert_eq!(artifact.frames, 3);
    assert_eq!(artifact.asset.metadata.color.assumed_fields, 0);
    for (i, channel) in [0, 1, 2].into_iter().enumerate() {
        let mut j = service.frame(artifact.asset(), FrameRequest::new(u64::try_from(i).unwrap() * 1_000_000, 16, 16).unwrap()).unwrap();
        let f = wait(&mut j).unwrap();
        assert_eq!((f.width, f.height), (16, 16));
        let pixel = f.pixels().get(..4).unwrap();
        assert!(pixel[channel] > 240, "actual decoded primary {pixel:?}");
        assert_eq!(pixel[3], 255);
        let mut hit = service.frame(artifact.asset(), FrameRequest::new(u64::try_from(i).unwrap() * 1_000_000, 16, 16).unwrap()).unwrap();
        assert!(f.shares_pixels(&wait(&mut hit).unwrap()));
    }
    let mut eos = service.frame(artifact.asset(), FrameRequest::new(3_000_000, 16, 16).unwrap()).unwrap();
    assert_eq!(wait(&mut eos).err(), Some(VideoError::NoFrame));
    drop(eos);
    drop(job);
    let ticket = service.begin_shutdown();
    let report = ticket.try_result().unwrap();
    assert!(report.cleanup_remaining);
    drop(artifact);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let r = ticket.try_result().unwrap();
        if !r.cleanup_remaining {
            assert!(r.children_stopped);
            break;
        }
        assert!(Instant::now() < deadline, "cleanup {r:?}");
        thread::sleep(Duration::from_millis(10));
    }
}

fn authored_input(untagged: bool, geometry: bool) -> Vec<u8> {
    authored_rotation(untagged, geometry, 90)
}
fn authored_rotation(untagged: bool, geometry: bool, angle: u16) -> Vec<u8> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-video-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("input.mp4");
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let mut args = process::args(&[
        "-v",
        "error",
        "-nostdin",
        "-y",
        "-filter_threads",
        "1",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        "16x8",
        "-r",
        "4",
        "-i",
        "pipe:0",
        "-vf",
        if geometry { "setpts=if(eq(N\\,2)\\,7.5\\,5+N)/TB,setsar=2/1" } else { "setsar=1/1" },
        "-c:v",
        "libx264",
        "-pix_fmt",
        "yuv420p",
        "-fps_mode",
        "passthrough",
    ]);
    if geometry {
        let input = args.iter().position(|s| s == "-vf").unwrap();
        args.splice(input..input, process::args(&["-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono"]));
        args.extend(process::args(&["-map", "0:v:0", "-map", "1:a:0", "-c:a", "aac", "-t", "9", "-copyts", "-avoid_negative_ts", "disabled"]));
    }
    if !untagged {
        args.extend(process::args(&["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]));
    }
    args.push(path.as_os_str().to_owned());
    let input: Vec<u8> = (0..3)
        .flat_map(|frame| {
            (0..8).flat_map(move |y| {
                (0..16).flat_map(move |x| {
                    let quadrant = if y < 4 && x < 8 {
                        0
                    } else if y < 4 {
                        1
                    } else {
                        2
                    };
                    match (quadrant + frame) % 3 {
                        0 => [255, 0, 0],
                        1 => [0, 255, 0],
                        _ => [0, 0, 255],
                    }
                })
            })
        })
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    let input = process::Input { stop, write: Box::new(move |w| w.write_all(&input).map_err(|_| VideoError::Io)) };
    let cancel = Arc::new(AtomicBool::new(false));
    process::run(
        &tool,
        &args,
        &dir,
        Some(input),
        1024,
        process::Watchdog {
            cancel: &cancel,
            closed: &cancel,
            deadline: Instant::now() + Duration::from_secs(10),
            counters: None,
            status: &Arc::default(),
            progress: None,
            sink: None,
        },
        &mut || {},
    )
    .unwrap();
    let read = if geometry {
        let rotated = dir.join("rotated.mp4");
        let mut args = process::args(&["-v", "error", "-nostdin", "-y", "-copyts", "-display_rotation", &angle.to_string(), "-i"]);
        args.push(path.into_os_string());
        args.extend(process::args(&["-c", "copy", "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]));
        args.push(rotated.as_os_str().to_owned());
        process::run(
            &tool,
            &args,
            &dir,
            None,
            1024,
            process::Watchdog {
                cancel: &cancel,
                closed: &cancel,
                deadline: Instant::now() + Duration::from_secs(10),
                counters: None,
                status: &Arc::default(),
                progress: None,
                sink: None,
            },
            &mut || {},
        )
        .unwrap();
        rotated
    } else {
        path
    };
    let bytes = fs::read(read).unwrap();
    assert!(bytes.len() < 65536);
    fs::remove_dir_all(dir).unwrap();
    bytes
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_untagged_policy_sar_rotation_vfr_and_nonzero_start() {
    let service = service();
    let bytes: Arc<[u8]> = Arc::from(authored_input(true, false));
    let mut strict = service.import(Arc::clone(&bytes), ColorPolicy::RequireDeclared).map_err(|e| e.0).unwrap();
    assert_eq!(wait(&mut strict).err(), Some(VideoError::Unsupported));
    drop(strict);
    let mut default = service.import(bytes, ColorPolicy::default()).map_err(|e| e.0).unwrap();
    let asset = wait(&mut default).unwrap();
    assert_ne!(asset.metadata.color.assumed_fields, 0);
    let mut frame = service.frame(&asset, FrameRequest::new(0, 16, 8).unwrap()).unwrap();
    assert!(wait(&mut frame).unwrap().pixels().get(..4).unwrap()[0] > 230);
    drop(frame);
    drop(asset);
    drop(default);
    let bytes: Arc<[u8]> = Arc::from(authored_input(false, true));
    let mut import = service.import(bytes, ColorPolicy::RequireDeclared).map_err(|e| e.0).unwrap();
    let asset = wait(&mut import).unwrap();
    assert_eq!(asset.metadata.rotation, 270);
    assert_eq!(asset.metadata.sar, (2, 1));
    assert_eq!(asset.metadata.format_start, 0);
    assert_eq!(asset.metadata.stream_start, 5_000_000);
    for (time, channel) in [(0, 1), (1_250_000, 0)] {
        let mut job = service.frame(&asset, FrameRequest::new(time, 64, 64).unwrap()).unwrap();
        let frame = wait(&mut job).unwrap();
        assert_eq!((frame.width, frame.height), (8, 32));
        let first = frame.pixels().get(..4).unwrap();
        assert!(first[channel] > 230, "stream-relative time {time}, 90 CCW first pixel {first:?}");
    }
    drop(asset);
    drop(import);
    let ticket = service.begin_shutdown();
    assert!(ticket.wait_blocking(Duration::from_secs(10)).is_ok());
}

#[test]
#[ignore = "explicit installed tools only"]
fn actual_cancel_unfinished_render_and_latest_scrub() {
    let service = service();
    let (mut sender, mut render) = service.render(RenderSpec::new(16, 16, (1, 1), 3, [0, 0, 0]).unwrap()).unwrap();
    sender.try_send(FramePacket { index: 0, rgba: Arc::from(vec![255; 1024]) }).map_err(|e| e.error).unwrap();
    render.cancel();
    assert_eq!(wait(&mut render).err(), Some(VideoError::Cancelled));
    drop(sender);
    drop(render);
    let bytes: Arc<[u8]> = Arc::from(authored_input(true, false));
    let mut import = service.import(bytes, ColorPolicy::default()).map_err(|e| e.0).unwrap();
    let asset = wait(&mut import).unwrap();
    let mut scrub = ScrubSession::default();
    let before = service.statistics().0;
    scrub.request(&asset, FrameRequest::new(0, 16, 8).unwrap());
    assert!(scrub.poll(&service).unwrap().is_none());
    let until = Instant::now() + Duration::from_secs(5);
    while service.statistics().0 == before {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    scrub.request(&asset, FrameRequest::new(250_000, 8, 4).unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(f) = scrub.poll(&service).unwrap() {
            assert_eq!(f.requested_time_us, 250_000);
            assert_eq!((f.width, f.height), (8, 4));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    drop(scrub);
    // Controlled operation-worker barrier: old completion remains in flight until
    // AFTER the newer scrub result has been published, without sleeping to guess.
    let mut old_job = service.frame(&asset, FrameRequest::new(0, 16, 8).unwrap()).unwrap();
    let old_frame = wait(&mut old_job).unwrap();
    drop(old_job);
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let completed = Arc::new(AtomicBool::new(false));
    let (entry, gate, done) = (Arc::clone(&entered), Arc::clone(&release), Arc::clone(&completed));
    let delayed = service
        .submit(Duration::from_secs(60), move |_, _, _| {
            entry.store(true, Ordering::Release);
            let until = Instant::now() + Duration::from_secs(10);
            while !gate.load(Ordering::Acquire) {
                if Instant::now() >= until {
                    return Err(VideoError::Timeout);
                }
                thread::sleep(Duration::from_millis(1));
            }
            done.store(true, Ordering::Release);
            Ok(old_frame)
        })
        .unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !entered.load(Ordering::Acquire) {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let mut scrub = ScrubSession { active: Some(delayed), pending: None };
    scrub.request(&asset, FrameRequest::new(500_000, 8, 4).unwrap());
    loop {
        if let Some(frame) = scrub.poll(&service).unwrap() {
            assert_eq!(frame.requested_time_us, 500_000);
            assert!(!completed.load(Ordering::Acquire), "old completion remains behind controlled barrier");
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    release.store(true, Ordering::Release);
    while !completed.load(Ordering::Acquire) {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    assert!(scrub.poll(&service).unwrap().is_none());
    // Exhaust only transient job admission, then retry the SAME latest request.
    let until = Instant::now() + Duration::from_secs(5);
    while service.usage().unwrap().2 != 1 {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let jobs = service.control.budget.limits.jobs - 1;
    let busy = service.control.budget.reserve(Usage { jobs, ..Usage::default() }).unwrap();
    scrub.request(&asset, FrameRequest::new(0, 8, 4).unwrap());
    assert!(scrub.poll(&service).unwrap().is_none());
    assert!(scrub.pending.is_some(), "Busy preserves latest pending request");
    drop(busy);
    loop {
        if let Some(frame) = scrub.poll(&service).unwrap() {
            assert_eq!(frame.requested_time_us, 0);
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    drop(scrub);
    drop(asset);
    drop(import);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}

#[test]
fn shutdown_wait_duration_overflow_returns_owning_ticket() {
    let budget = Arc::new(Budget { used: Mutex::new(Usage::default()), limits: VideoLimits::default() });
    let control = Arc::new(Control {
        counters: Arc::new(process::Counters::default()),
        closed: Arc::new(AtomicBool::new(false)),
        budget,
        id: 0,
        report: Mutex::new(ShutdownReport { cleanup_remaining: true, ..ShutdownReport::default() }),
        render_active: AtomicBool::new(false),
    });
    let failure = ShutdownTicket { control: Arc::clone(&control) }.wait_blocking(Duration::MAX).err().unwrap();
    assert_eq!(failure.error, VideoError::Invalid);
    assert!(Arc::ptr_eq(&failure.ticket.control, &control));
}
#[test]
fn real_frame_aliases_retain_quota_until_last_owner() {
    let budget = Arc::new(Budget { used: Mutex::new(Usage::default()), limits: VideoLimits::default().lower_retained(8).unwrap() });
    let frame = VideoFrame {
        data: Arc::new(FrameData { pixels: vec![1; 8], _lease: budget.reserve(Usage { bytes: 8, ..Usage::default() }).unwrap() }),
        width: 2,
        height: 1,
        requested_time_us: 0,
    };
    let cached = frame.clone();
    let caller = frame.clone();
    drop(frame);
    drop(cached);
    assert_eq!(budget.used.lock().unwrap().bytes, 8);
    assert!(budget.reserve(Usage { bytes: 1, ..Usage::default() }).is_err());
    assert_eq!(caller.pixels(), &[1; 8]);
    drop(caller);
    assert_eq!(budget.used.lock().unwrap().bytes, 0);
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_decode_supplies_active_render_and_retained_cancelled_sender_is_busy() {
    let service = service();
    let bytes: Arc<[u8]> = Arc::from(authored_input(true, false));
    let mut import = service.import(bytes, ColorPolicy::default()).map_err(|e| e.0).unwrap();
    let asset = wait(&mut import).unwrap();
    let spec = RenderSpec::new(16, 8, (4, 1), 3, [0, 0, 0]).unwrap();
    let (mut sender, mut render) = service.render(spec).unwrap();
    let ready_deadline = Instant::now() + Duration::from_secs(5);
    while !sender.admission.writer_ready.load(Ordering::Acquire) {
        assert!(Instant::now() < ready_deadline, "render input worker must be live before decode");
        thread::sleep(Duration::from_millis(1));
    }
    let before = service.statistics();
    assert_eq!(service.render(spec).err().unwrap(), VideoError::Busy);
    assert_eq!(service.statistics(), before);
    let deadline = Instant::now() + Duration::from_secs(15);
    for index in 0..3 {
        let mut decode = service.frame(&asset, FrameRequest::new(u64::from(index) * 250_000, 16, 8).unwrap()).unwrap();
        let frame = wait(&mut decode).unwrap();
        let mut packet = FramePacket { index, rgba: Arc::from(frame.pixels()) };
        loop {
            assert!(Instant::now() < deadline);
            match sender.try_send(packet) {
                Ok(()) => break,
                Err(error) if error.error == VideoError::Busy => {
                    packet = error.packet;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{}", error.error),
            }
        }
    }
    assert!(sender.finish().is_ok());
    let rendered = wait(&mut render).unwrap();
    assert_eq!(rendered.frames(), 3);
    assert!(service.usage().unwrap().1 < 1024 * 1024, "verified output shrinks maximum disk reservation");
    drop(rendered);
    drop(render);
    let (sender, mut cancelled) = service.render(spec).unwrap();
    cancelled.cancel();
    assert_eq!(wait(&mut cancelled).err(), Some(VideoError::Cancelled));
    assert_eq!(service.render(spec).err().unwrap(), VideoError::Busy);
    drop(sender);
    drop(cancelled);
    let (sender, mut next) = service.render(spec).unwrap();
    next.cancel();
    drop(sender);
    assert_eq!(wait(&mut next).err(), Some(VideoError::Cancelled));
    drop(next);
    drop(asset);
    drop(import);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}

pub(super) fn isolated_context() -> Context {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    // The folder stays behind and process ids come round again, so the name has the time in it too.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("nodecraft-video-state-test-{}-{nanos}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let config = ServiceConfig::new(
        ToolPaths::new(std::env::current_exe().unwrap(), std::env::current_exe().unwrap()).unwrap(),
        std::env::temp_dir(),
        VideoLimits::default(),
    )
    .unwrap();
    let budget = Arc::new(Budget { used: Mutex::new(Usage::default()), limits: config.limits });
    let base = Arc::new(budget.reserve(Usage::default()).unwrap());
    Context {
        _base: base,
        config,
        dir,
        control: Arc::new(Control {
            counters: Arc::new(process::Counters::default()),
            closed: Arc::new(AtomicBool::new(false)),
            budget,
            id,
            report: Mutex::new(ShutdownReport::default()),
            render_active: AtomicBool::new(false),
        }),
        registry: Arc::new(Mutex::new(RecordRegistry { records: Vec::with_capacity(1024), next: 0 })),
        cache: Arc::new(Mutex::new(FrameCache::default())),
        present: Arc::new(Mutex::new(BTreeSet::new())),
        filter_script_option: None,
        status: Arc::default(),
    }
}
/// A service whose workers are the test itself: it runs a queued job when it calls the function.
fn unmanned() -> (VideoService, impl FnMut()) {
    let mut ctx = isolated_context();
    let (tx, rx) = mpsc::sync_channel::<Work>(4);
    let service = VideoService { tx, control: Arc::clone(&ctx.control) };
    (service, move || rx.try_recv().unwrap()(&mut ctx))
}
#[test]
fn waiting_for_other_videos_does_not_use_up_a_jobs_time() {
    let (service, mut work) = unmanned();
    let budget = Duration::from_millis(400);
    let mut staged = service
        .stage(Arc::from(vec![7u8; 64]), budget, |ctx, bytes, cancel, deadline| ctx.write_staged(bytes, &[], cancel, deadline).map(|(pin, ..)| pin))
        .ok()
        .unwrap();
    assert_eq!(staged.progress(), None, "still waiting");
    thread::sleep(budget * 2);
    work();
    let pin = staged.try_result().unwrap().unwrap();
    assert!(staged.progress().is_some());
    // Reading a finished render back waits in the same queue.
    let mut read = service.read_pin(&pin, 0, 64, budget).unwrap();
    thread::sleep(budget * 2);
    work();
    assert_eq!(read.try_result().unwrap().unwrap().bytes(), [7u8; 64]);
    // Its own work is still bounded.
    let mut slow = service
        .submit(Duration::from_millis(20), |_, _, deadline| {
            thread::sleep(Duration::from_millis(60));
            check_deadline(deadline)
        })
        .unwrap();
    work();
    assert_eq!(slow.try_result().err(), Some(VideoError::Timeout));
    // And one cancelled while it waited never starts.
    let mut cancelled = service.submit(budget, |_, _, _| -> Result<()> { panic!("it was cancelled") }).unwrap();
    cancelled.cancel();
    work();
    assert_eq!(cancelled.try_result().err(), Some(VideoError::Cancelled));
}
#[test]
fn cleanup_backoff_retains_file_quota_and_creation_unwind_is_cleanup_eligible() {
    let mut context = isolated_context();
    let (pin, path) = context.record(17).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    drop(pin);
    context.cleanup();
    let retry = context.registry.lock().unwrap().records.first().unwrap().retry;
    assert_eq!(context.registry.lock().unwrap().records.first().unwrap().delay, Duration::from_millis(200));
    context.cleanup();
    assert_eq!(context.registry.lock().unwrap().records.first().unwrap().retry, retry, "no hot retry before backoff");
    assert_eq!(context.control.budget.used.lock().unwrap().disk, 17);
    fs::remove_dir(&path).unwrap();
    context.registry.lock().unwrap().records.first_mut().unwrap().retry = Instant::now();
    context.cleanup();
    assert_eq!(context.control.budget.used.lock().unwrap().disk, 0);
    let (pin, _) = context.record(9).unwrap();
    context.registry.lock().unwrap().records.first_mut().unwrap().creating = true;
    let registry = Arc::clone(&context.registry);
    let id = pin.id;
    assert!(
        std::panic::catch_unwind(move || {
            let _guard = CreationGuard { registry, id };
            panic!("authored worker unwind");
        })
        .is_err()
    );
    assert!(!context.registry.lock().unwrap().records.first().unwrap().creating);
    drop(pin);
    context.cleanup();
    assert_eq!(context.control.budget.used.lock().unwrap().records, 0);
    fs::remove_dir(&context.dir).unwrap();
}
#[test]
fn expired_stage_refuses_before_child_or_capture_and_directory_guard_cleans_errors() {
    let mut context = isolated_context();
    let counters = Arc::clone(&context.control.counters);
    let cancel = Arc::new(AtomicBool::new(false));
    assert_eq!(context.run(&std::env::current_exe().unwrap(), &[], None, 1024, &cancel, Instant::now()).err(), Some(VideoError::Timeout));
    assert_eq!(counters.spawned.load(Ordering::Relaxed), 0);
    assert_eq!(counters.captured.load(Ordering::Relaxed), 0);
    assert_eq!(context.control.budget.used.lock().unwrap().bytes, 0);
    let path = context.dir.join("owned-startup");
    fs::create_dir(&path).unwrap();
    {
        let _guard = DirectoryGuard(Some(path.clone()));
    }
    assert!(!path.exists());
    fs::remove_dir(&context.dir).unwrap();
}

#[test]
fn poisoned_registry_failed_unlink_keeps_lease_and_worker_fault_drains_queued_pins() {
    let mut context = isolated_context();
    let (pin, path) = context.record(23).unwrap();
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    drop(pin);
    let registry = Arc::clone(&context.registry);
    assert!(
        thread::spawn(move || {
            let _lock = registry.lock().unwrap();
            panic!("authored poisoned registry");
        })
        .join()
        .is_err()
    );
    context.cleanup();
    assert_eq!(context.control.budget.used.lock().unwrap().disk, 23);
    assert!(context.registry.lock().unwrap_or_else(std::sync::PoisonError::into_inner).records.first().unwrap().payload.is_some());
    fs::remove_dir(&path).unwrap();
    context.registry.lock().unwrap_or_else(std::sync::PoisonError::into_inner).records.first_mut().unwrap().retry = Instant::now();
    context.cleanup();
    assert_eq!(context.control.budget.used.lock().unwrap().disk, 0);
    fs::remove_dir(&context.dir).unwrap();
    // Admission is fail-closed after poison; queue-drain proof uses a fresh service.
    let mut context = isolated_context();
    let (pin, _) = context.record(7).unwrap();
    let (tx, rx) = mpsc::sync_channel::<Work>(2);
    let (result_tx, result_rx) = mpsc::sync_channel(1);
    tx.send(Box::new(move |context| {
        assert!(context.control.closed.load(Ordering::Acquire));
        drop(pin);
        let _ = result_tx.send(Err::<(), _>(VideoError::Cancelled));
    }))
    .unwrap();
    let queue = Arc::new(Mutex::new(rx));
    let poison = Arc::clone(&queue);
    let worker = thread::spawn(move || {
        let _lock = poison.lock().unwrap();
        panic!("authored worker failure with queued pin");
    });
    let until = Instant::now() + Duration::from_secs(5);
    while !worker.is_finished() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let budget = Arc::clone(&context.control.budget);
    let directory = context.dir.clone();
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    let supervisor = thread::spawn(move || {
        context.serve(vec![worker], queue);
        let _ = done_tx.send(());
    });
    done_rx.recv_timeout(Duration::from_secs(3)).expect("bounded worker-fault shutdown acknowledgement");
    supervisor.join().unwrap();
    assert_eq!(result_rx.try_recv().unwrap(), Err(VideoError::Cancelled));
    assert_eq!(budget.used.lock().unwrap().disk, 0);
    assert!(!directory.exists());
}
#[test]
fn tiny_cache_capacity_is_retained_charged_and_eviction_preserves_external_aliases() {
    let mut context = isolated_context();
    let cache_bytes = MAX_CACHE_ENTRIES * std::mem::size_of::<Cached>();
    context._base = Arc::new(context.control.budget.reserve(Usage { bytes: cache_bytes, ..Usage::default() }).unwrap());
    *context.cache.lock().unwrap() = FrameCache::preallocated().unwrap();
    let mut alias = None;
    for index in 0..MAX_CACHE_ENTRIES + 1 {
        let frame = VideoFrame {
            data: Arc::new(FrameData { pixels: vec![1; 4], _lease: context.control.budget.reserve(Usage { bytes: 4, ..Usage::default() }).unwrap() }),
            width: 1,
            height: 1,
            requested_time_us: u64::try_from(index).unwrap(),
        };
        if index == 0 {
            alias = Some(frame.clone());
        }
        context.cache_frame(1, FrameRequest::new(u64::try_from(index).unwrap(), 1, 1).unwrap(), &frame).unwrap();
    }
    let cache = context.cache.lock().unwrap();
    assert_eq!(cache.entries.len(), MAX_CACHE_ENTRIES);
    assert_eq!(cache.entries.capacity(), MAX_CACHE_ENTRIES);
    assert_eq!(cache.bytes, MAX_CACHE_ENTRIES * 132);
    drop(cache);
    assert_eq!(context.control.budget.used.lock().unwrap().bytes, cache_bytes + MAX_CACHE_ENTRIES * 132 + 4);
    let removed = {
        let mut cache = context.cache.lock().unwrap();
        cache.bytes = 0;
        cache.entries.drain(..).collect::<Vec<_>>()
    };
    drop(removed);
    assert_eq!(context.cache.lock().unwrap().entries.capacity(), MAX_CACHE_ENTRIES);
    assert_eq!(context.control.budget.used.lock().unwrap().bytes, cache_bytes + 4);
    drop(alias);
    assert_eq!(context.control.budget.used.lock().unwrap().bytes, cache_bytes);
    fs::remove_dir(&context.dir).unwrap();
}

#[test]
#[ignore = "explicit installed tools only"]
fn actual_all_quarter_rotations_preserve_pixel_orientation() {
    let service = service();
    for (angle, clockwise, dimensions, channel) in [(0, 0, (32, 8), 0), (90, 270, (8, 32), 1), (180, 180, (32, 8), 2), (270, 90, (8, 32), 2)] {
        let bytes: Arc<[u8]> = Arc::from(authored_rotation(false, true, angle));
        let mut import = service.import(bytes, ColorPolicy::RequireDeclared).map_err(|error| error.0).unwrap();
        let asset = wait(&mut import).unwrap();
        assert_eq!(asset.metadata.rotation, clockwise);
        let mut decode = service.frame(&asset, FrameRequest::new(0, 64, 64).unwrap()).unwrap();
        let frame = wait(&mut decode).unwrap();
        assert_eq!((frame.width, frame.height), dimensions);
        assert!(frame.pixels().get(channel).copied().unwrap() > 230, "angle={angle}, pixel={:?}", frame.pixels().get(..4));
        drop(frame);
        drop(decode);
        drop(asset);
        drop(import);
    }
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}

#[test]
fn bounded_public_admission_returns_original_inputs_and_packet_without_side_effects() {
    let mut context = isolated_context();
    let (tx, rx) = mpsc::sync_channel::<Work>(0);
    let service = VideoService { tx, control: Arc::clone(&context.control) };
    let input: Arc<[u8]> = Arc::from([1, 2, 3, 4]);
    let failure = service.import(Arc::clone(&input), ColorPolicy::default()).err().unwrap();
    assert_eq!(failure.0, VideoError::Busy);
    assert!(Arc::ptr_eq(&input, &failure.1));
    assert_eq!(service.usage().unwrap(), (0, 0, 0, 0));
    assert_eq!(service.statistics(), (0, 0));
    drop(rx);
    drop(service);
    fs::remove_dir(&context.dir).unwrap();
    // A queued render owns its envelope before any frame is accepted; invalid
    // packets are returned with the identical immutable payload owner.
    context = isolated_context();
    let (tx, rx) = mpsc::sync_channel::<Work>(1);
    let service = VideoService { tx, control: Arc::clone(&context.control) };
    let spec = RenderSpec::new(2, 2, (1, 1), 1, [0, 0, 0]).unwrap();
    let (mut sender, mut job) = service.render(spec).unwrap();
    let reserved = service.usage().unwrap();
    let rgba: Arc<[u8]> = Arc::from([255; 16]);
    let refusal = sender.try_send(FramePacket { index: 1, rgba: Arc::clone(&rgba) }).err().unwrap();
    assert_eq!(refusal.error, VideoError::Invalid);
    assert!(Arc::ptr_eq(&rgba, &refusal.packet.rgba));
    assert_eq!(service.usage().unwrap(), reserved);
    sender.try_send(FramePacket { index: 0, rgba }).map_err(|error| error.error).unwrap();
    assert_eq!(service.usage().unwrap(), reserved, "packet uses pre-admitted envelope, no double charge");
    assert!(sender.finish().is_ok());
    assert_eq!(service.render(spec).err().unwrap(), VideoError::Busy, "queued operation still owns slot");
    context.control.closed.store(true, Ordering::Release);
    rx.try_recv().unwrap()(&mut context);
    assert_eq!(wait(&mut job).err(), Some(VideoError::Cancelled));
    drop(job);
    assert_eq!(service.usage().unwrap(), (0, 0, 0, 0));
    fs::remove_dir(&context.dir).unwrap();
}

#[test]
fn failed_actual_startup_removes_its_directory() {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let scratch = std::env::temp_dir().join(format!("nodecraft-video-startup-test-{}-{id}", std::process::id()));
    fs::create_dir(&scratch).unwrap();
    let tool = std::env::current_exe().unwrap();
    let config = ServiceConfig::new(ToolPaths::new(tool.clone(), tool).unwrap(), scratch.clone(), VideoLimits::default()).unwrap();
    let mut opening = VideoService::begin_open(config).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match opening.try_result() {
            Err(_) => break,
            Ok(None) => {}
            Ok(Some(_)) => panic!("test harness is not ffmpeg"),
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
    fs::remove_dir(scratch).unwrap();
}

#[test]
#[ignore = "explicit installed tools only"]
fn actual_output_quota_refuses_partial_file_without_becoming_user_cancel() {
    let limits = VideoLimits { output: 64, ..VideoLimits::default() };
    let service = service_limits(limits);
    let spec = RenderSpec::new(16, 16, (1, 1), 3, [0, 0, 0]).unwrap();
    let (mut sender, mut job) = service.render(spec).unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    for index in 0..3 {
        let mut packet = FramePacket { index, rgba: Arc::from([255; 1024]) };
        loop {
            assert!(Instant::now() < until);
            match sender.try_send(packet) {
                Ok(()) => break,
                Err(error) if error.error == VideoError::Busy => {
                    packet = error.packet;
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) if error.error == VideoError::Closed => break,
                Err(error) => panic!("{}", error.error),
            }
        }
    }
    let _ = sender.finish();
    assert_eq!(wait(&mut job).err(), Some(VideoError::Limit));
    assert!(!job.cancel.load(Ordering::Acquire), "quota enforcement must not impersonate caller cancellation");
    drop(job);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}

/// A clip FFmpeg draws itself: a test card, optionally with a tone, in the given container.
fn generated(name: &str, size: &str, seconds: &str, tone: bool, webm: bool) -> Vec<u8> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-compose-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(if webm { format!("{name}.webm") } else { format!("{name}.mp4") });
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let card = format!("testsrc2=size={size}:rate=10:duration={seconds}");
    let mut args = process::args(&["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", &card]);
    if tone {
        args.extend(process::args(&["-f", "lavfi", "-i", &format!("sine=frequency=440:duration={seconds}")]));
    }
    if webm {
        args.extend(process::args(&["-c:v", "libvpx-vp9", "-deadline", "realtime"]));
    } else {
        args.extend(process::args(&["-c:v", "libx264"]));
    }
    args.extend(process::args(&["-pix_fmt", "yuv420p", "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]));
    if tone {
        args.extend(process::args(&["-c:a", if webm { "libopus" } else { "aac" }]));
    }
    args.push(path.as_os_str().to_owned());
    let status = std::process::Command::new(tool).args(&args).status().unwrap();
    assert!(status.success());
    let bytes = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    bytes
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_compose_cuts_clips_that_are_not_whole_frames() {
    let service = service();
    let mut job = service.import(Arc::from(generated("a", "64x48", "2", true, false)), ColorPolicy::default()).ok().unwrap();
    let asset = wait(&mut job).unwrap();
    // 1.001 s at 30 fps would keep 31 frames each if trimmed by time; four cuts, four stray frames.
    let clips = (0..4).map(|_| ComposeClip::new(asset.clone(), 0, 1_001_000).unwrap()).collect();
    let spec = ComposeSpec::new(64, 48, (30, 1), [0, 0, 0], clips).unwrap();
    assert_eq!(spec.duration_us(), 4_000_000);
    let mut job = service.compose(spec).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let video = loop {
        if let Some(video) = job.try_result().unwrap() {
            break video;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    assert!(video.frames().abs_diff(120) <= 1, "{} frames", video.frames());
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_compose_stitches_four_clips_with_fades_crosses_and_sound() {
    let service = service();
    let mut assets = Vec::new();
    for (name, size, tone, webm) in [("a", "64x48", true, false), ("b", "64x48", true, false), ("c", "64x48", false, true), ("d", "48x64", true, false)] {
        let mut job = service.import(Arc::from(generated(name, size, "2", tone, webm)), ColorPolicy::default()).ok().unwrap();
        let asset = wait(&mut job).unwrap();
        assert_eq!(asset.metadata().has_audio(), tone, "{name}");
        assets.push(asset);
    }
    let [a, b, c, d] = <[VideoAsset; 4]>::try_from(assets).ok().unwrap();
    let clips = vec![
        ComposeClip::new(a, 0, 2_000_000).unwrap().with_fades(500_000, 0).unwrap().with_transition(500_000).unwrap(),
        ComposeClip::new(b, 500_000, 2_000_000).unwrap().with_volume(500, false).unwrap(),
        ComposeClip::new(c, 0, 1_500_000).unwrap().with_transition(300_000).unwrap(),
        ComposeClip::new(d, 0, 2_000_000).unwrap().with_fades(0, 500_000).unwrap(),
    ];
    let spec = ComposeSpec::new(64, 48, (10, 1), [0, 0, 0], clips).unwrap();
    assert_eq!(spec.duration_us(), 6_200_000);
    let mut job = service.compose(spec.clone()).unwrap();
    assert_eq!(service.compose(spec).err(), Some(VideoError::Busy), "one render at a time");
    let deadline = Instant::now() + Duration::from_secs(120);
    let video = loop {
        if let Some(video) = job.try_result().unwrap() {
            break video;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    assert!(video.frames().abs_diff(62) <= 2, "{} frames", video.frames());
    let m = video.asset().metadata();
    assert_eq!((m.width, m.height), (64, 48));
    assert!(m.has_audio());
    assert!(m.duration_us.abs_diff(6_200_000) <= 300_000, "{}", m.duration_us);
    let luma = |time_us: u64| {
        let mut job = service.frame(video.asset(), FrameRequest::new(time_us, 64, 48).unwrap()).unwrap();
        let frame = wait(&mut job).unwrap();
        frame.pixels().chunks(4).map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum::<u64>() / (64 * 48)
    };
    assert!(luma(0) < 20, "the fade in starts on black");
    assert!(luma(1_000_000) > 100, "the card shows once faded in");
    // d is portrait, so its frames are letterboxed with black bars at the sides.
    let mut job = service.frame(video.asset(), FrameRequest::new(5_000_000, 64, 48).unwrap()).unwrap();
    let frame = wait(&mut job).unwrap();
    assert!(frame.pixels().get(..4).unwrap().iter().take(3).all(|v| *v < 20), "left bar is background");
    drop(job);
    drop(video);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
/// A half-second beep FFmpeg writes as 16-bit WAV.
fn beep() -> Vec<u8> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-beep-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("beep.wav");
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let args = process::args(&["-v", "error", "-nostdin", "-y", "-f", "lavfi", "-i", "sine=frequency=1000:duration=0.5", "-c:a", "pcm_s16le", "-ar", "44100"]);
    let status = std::process::Command::new(tool).args(&args).arg(&path).status().unwrap();
    assert!(status.success());
    let bytes = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    bytes
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_layers_align_sound_to_picture() {
    let service = service();
    let mut job = service.import(Arc::from(generated("main", "64x48", "2", false, false)), ColorPolicy::default()).ok().unwrap();
    let card = wait(&mut job).unwrap();
    let mut job = service.import_audio(Arc::from(beep())).ok().unwrap();
    let sound = wait(&mut job).unwrap();
    assert!(sound.metadata().duration_us.abs_diff(500_000) < 30_000, "{}", sound.metadata().duration_us);
    let mut job = service.stage_still(Arc::from(vec![255u8; 16 * 16 * 4]), 16, 16).ok().unwrap();
    let white = wait(&mut job).unwrap();
    let mut job = service.import_audio(Arc::from(vec![0u8; 64])).ok().unwrap();
    assert_eq!(wait(&mut job).err(), Some(VideoError::Unsupported), "not a sound file");
    // A black main track of 1 s, then the beep and a white square both at 1.5 s; the output runs to 2 s.
    let black = ComposeClip::new(card, 0, 1_000_000).unwrap().with_fades(1_000_000, 0).unwrap();
    let spec = ComposeSpec::new(64, 48, (10, 1), [0, 0, 0], vec![black])
        .unwrap()
        .with_layers(vec![(ComposeClip::audio(sound, 0, 500_000).unwrap(), 1_500_000), (ComposeClip::still(white, 500_000).unwrap(), 1_500_000)])
        .unwrap();
    assert_eq!(spec.duration_us(), 2_000_000);
    let mut job = service.compose(spec).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let video = loop {
        if let Some(video) = job.try_result().unwrap() {
            break video;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    assert!(video.frames().abs_diff(20) <= 1, "{} frames", video.frames());
    let luma = |time_us: u64| {
        let mut job = service.frame(video.asset(), FrameRequest::new(time_us, 64, 48).unwrap()).unwrap();
        let frame = wait(&mut job).unwrap();
        frame.pixels().chunks(4).map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum::<u64>() / (64 * 48)
    };
    assert!(luma(1_400_000) < 20, "nothing shows before 1.5 s");
    assert!(luma(1_600_000) > 100, "the white square shows at 1.5 s");
    // Decode the render's sound and find where the beep starts.
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < video.bytes() {
        let length = usize::try_from((video.bytes() - bytes.len() as u64).min(1024 * 1024)).unwrap();
        let mut job = service.read_chunk(video.asset(), bytes.len() as u64, length).unwrap();
        bytes.extend_from_slice(wait(&mut job).unwrap().bytes());
    }
    let dir = std::env::temp_dir().join(format!("nodecraft-align-{}-{}", std::process::id(), SERVICE_ID.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("out.webm");
    fs::write(&path, &bytes).unwrap();
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let out = std::process::Command::new(tool).args(["-v", "error", "-i"]).arg(&path).args(["-f", "s16le", "-ac", "1", "-ar", "48000", "-"]).output().unwrap();
    fs::remove_dir_all(&dir).unwrap();
    assert!(out.status.success());
    let samples: Vec<i16> = out.stdout.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    let onset = samples.iter().position(|s| s.unsigned_abs() > 2000).unwrap();
    let onset_us = onset as u64 * 1_000_000 / 48_000;
    assert!(onset_us.abs_diff(1_500_000) < 30_000, "the beep starts with the picture: {onset_us}");
    let end_us = samples.iter().rposition(|s| s.unsigned_abs() > 2000).unwrap() as u64 * 1_000_000 / 48_000;
    assert!(end_us.abs_diff(2_000_000) < 40_000, "{end_us}");
    drop(video);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_compose_places_turns_and_speeds_up_clips() {
    let service = service();
    let mut job = service.import(Arc::from(generated("fast", "64x48", "2", true, false)), ColorPolicy::default()).ok().unwrap();
    let card = wait(&mut job).unwrap();
    let mut job = service.stage_still(Arc::from(vec![255u8; 16 * 16 * 4]), 16, 16).ok().unwrap();
    let white = wait(&mut job).unwrap();
    // Two seconds of the card at twice the speed, shrunk into the left half; a white square,
    // turned and half see-through, in the right half.
    let small = Placement { pos_x: 250, scale: 500, ..Placement::IDENTITY };
    let main = ComposeClip::new(card, 0, 2_000_000).unwrap().with_speed(2000).unwrap().with_placement(small).unwrap();
    assert_eq!(main.length_us(), 1_000_000);
    let square = Placement { pos_x: 750, pos_y: 500, scale: 250, rotation: 45, opacity: 500, ..Placement::IDENTITY };
    let layer = ComposeClip::still(white, 1_000_000).unwrap().with_placement(square).unwrap();
    let spec = ComposeSpec::new(64, 48, (10, 1), [0, 0, 0], vec![main]).unwrap().with_layers(vec![(layer, 0)]).unwrap().with_quality(Quality::Draft);
    assert_eq!(spec.duration_us(), 1_000_000);
    let mut job = service.compose(spec).unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let video = loop {
        if let Some(video) = job.try_result().unwrap() {
            break video;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    };
    assert!(video.frames().abs_diff(10) <= 1, "{} frames", video.frames());
    assert!(video.asset().metadata().has_audio());
    let mut job = service.frame(video.asset(), FrameRequest::new(500_000, 64, 48).unwrap()).unwrap();
    let frame = wait(&mut job).unwrap();
    let at = |x: usize, y: usize| frame.pixels().get((y * 64 + x) * 4..(y * 64 + x) * 4 + 3).unwrap().iter().map(|v| u32::from(*v)).sum::<u32>();
    assert!(at(2, 4) < 40 && at(61, 2) < 40 && at(16, 44) < 40, "around the card and the square is background");
    // One pixel of the card can be nearly black: what shows is that the card as a whole isn't.
    let card = (14..34).flat_map(|y| (2..30).map(move |x| (x, y))).map(|(x, y)| at(x, y)).sum::<u32>() / (20 * 28);
    assert!(card > 150, "the card shows in the left half: {card} on average");
    assert!(at(48, 24) > 250 && at(48, 24) < 600, "the square is half see-through: {}", at(48, 24));
    drop(job);
    drop(video);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
/// Ten minutes at 30 a second, red until 590 s and green after, keyframes every 10 s.
fn long_red_then_green() -> Vec<u8> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-long-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("long.mp4");
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let graph = "color=c=red:s=320x240:r=30:d=590[a];color=c=lime:s=320x240:r=30:d=10[b];[a][b]concat=n=2:v=1:a=0";
    let mut args = process::args(&["-v", "error", "-nostdin", "-y", "-filter_complex", graph]);
    args.extend(process::args(&["-c:v", "libx264", "-preset", "ultrafast", "-g", "300", "-pix_fmt", "yuv420p"]));
    args.extend(process::args(&["-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]));
    args.push(path.as_os_str().to_owned());
    let status = std::process::Command::new(tool).args(&args).status().unwrap();
    assert!(status.success());
    let bytes = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    bytes
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_a_late_frame_is_exact_and_costs_no_more_than_an_early_one() {
    let service = service();
    let mut job = service.import(Arc::from(long_red_then_green()), ColorPolicy::default()).ok().unwrap();
    let asset = wait(&mut job).unwrap();
    let grab = |time: u64| {
        let started = Instant::now();
        let mut job = service.frame(&asset, FrameRequest::new(time, 32, 24).unwrap()).unwrap();
        let pixel: [u8; 4] = wait(&mut job).unwrap().pixels().get(..4).unwrap().try_into().unwrap();
        (pixel, started.elapsed())
    };
    let (early, early_took) = grab(1_000_000);
    // The last red frame starts at 589.9666 s; the first green one at 590 s, between keyframes.
    let (red, _) = grab(589_950_000);
    let (green, late_took) = grab(590_000_000);
    assert!(early[0] > 200 && early[1] < 60, "{early:?}");
    assert!(red[0] > 200 && red[1] < 60, "the frame before the switch is red: {red:?}");
    assert!(green[1] > 200 && green[0] < 60, "the frame at the switch is green: {green:?}");
    // Decoding from the start would read 17,700 frames for the late grab.
    assert!(late_took < early_took * 4 + Duration::from_secs(1), "early {early_took:?}, late {late_took:?}");
}
/// Three seconds at 10 a second, red then blue from 1.5 s, with a tone; MP4 with AAC or WebM with Opus.
fn hard_cut(webm: bool) -> Vec<u8> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-cut-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join(if webm { "cut.webm" } else { "cut.mp4" });
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let graph = "color=c=red:s=64x48:r=10:d=1.5[a];color=c=blue:s=64x48:r=10:d=1.5[b];[a][b]concat=n=2:v=1:a=0[v];sine=frequency=440:duration=3[s]";
    let mut args = process::args(&["-v", "error", "-nostdin", "-y", "-filter_complex", graph, "-map", "[v]", "-map", "[s]"]);
    if webm {
        args.extend(process::args(&["-c:v", "libvpx-vp9", "-deadline", "realtime", "-c:a", "libopus"]));
    } else {
        args.extend(process::args(&["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"]));
    }
    args.extend(process::args(&["-pix_fmt", "yuv420p", "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709", "-color_range", "tv"]));
    args.push(path.as_os_str().to_owned());
    let status = std::process::Command::new(tool).args(&args).status().unwrap();
    assert!(status.success());
    let bytes = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    bytes
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_scenes_find_a_hard_cut_and_nothing_else() {
    let service = service();
    for webm in [false, true] {
        let mut job = service.import(Arc::from(hard_cut(webm)), ColorPolicy::default()).ok().unwrap();
        let asset = wait(&mut job).unwrap();
        let mut job = service.scenes(&asset, 300).unwrap();
        assert_eq!(wait(&mut job).unwrap(), vec![1_500_000], "webm {webm}");
        assert_eq!(service.scenes(&asset, 49).err(), Some(VideoError::Invalid));
        assert_eq!(service.scenes(&asset, 1001).err(), Some(VideoError::Invalid));
    }
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_extract_audio_writes_a_probed_ogg_copied_or_encoded() {
    let service = service();
    for webm in [false, true] {
        let mut job = service.import(Arc::from(hard_cut(webm)), ColorPolicy::default()).ok().unwrap();
        let video = wait(&mut job).unwrap();
        let mut job = service.extract_audio(&video).unwrap();
        let sound = wait(&mut job).unwrap();
        let m = sound.asset().metadata();
        assert!(m.duration_us.abs_diff(3_000_000) < 60_000, "webm {webm}: {} µs", m.duration_us);
        assert_eq!(m.codec, "opus");
        // AAC is encoded to stereo; Opus is copied as it was, one channel.
        assert_eq!((m.sample_rate, m.channels), (48_000, if webm { 1 } else { 2 }), "webm {webm}");
        let mut job = service.read_audio_chunk(sound.asset(), 0, 4).unwrap();
        assert_eq!(wait(&mut job).unwrap().bytes(), b"OggS");
        assert!(sound.bytes() > 0);
    }
    let mut job = service.import(Arc::from(generated("silent", "64x48", "1", false, false)), ColorPolicy::default()).ok().unwrap();
    let silent = wait(&mut job).unwrap();
    assert_eq!(service.extract_audio(&silent).err(), Some(VideoError::Invalid));
    drop(silent);
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
/// A clip made by FFmpeg with these arguments, `out.mp4` last.
fn made(args: &[&str]) -> Arc<[u8]> {
    let id = SERVICE_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("nodecraft-made-fixture-{}-{id}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("out.mp4");
    let tool = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let status = std::process::Command::new(tool).args(["-v", "error", "-nostdin", "-y"]).args(args).arg(&path).status().unwrap();
    assert!(status.success());
    let bytes = fs::read(&path).unwrap();
    fs::remove_dir_all(&dir).unwrap();
    Arc::from(bytes)
}
/// Two seconds of silence, then a tone until 4 s, under four seconds of picture.
fn late_sound() -> Arc<[u8]> {
    made(&[
        "-f",
        "lavfi",
        "-i",
        "color=red:s=64x48:r=10:d=4",
        "-itsoffset",
        "2",
        "-f",
        "lavfi",
        "-i",
        "sine=440:d=2:r=48000",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-pix_fmt",
        "yuv420p",
        "-c:a",
        "aac",
    ])
}
/// The loudest sample between two times, in seconds, of mono or interleaved 16-bit `samples`.
fn loudest(samples: &[i16], per_second: f64, from: f64, to: f64) -> u16 {
    samples.get((from * per_second) as usize..(to * per_second) as usize).unwrap().iter().map(|s| s.unsigned_abs()).max().unwrap()
}
fn finished<T>(job: &mut VideoJob<T>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        if let Some(value) = job.try_result()? {
            return Ok(value);
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
}
fn all_bytes(service: &VideoService, video: &RenderedVideo) -> Arc<[u8]> {
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < video.bytes() {
        let length = usize::try_from((video.bytes() - bytes.len() as u64).min(1024 * 1024)).unwrap();
        bytes.extend_from_slice(finished(&mut service.read_chunk(video.asset(), bytes.len() as u64, length).unwrap()).unwrap().bytes());
    }
    Arc::from(bytes)
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_sound_that_starts_late_stays_late_in_a_render_and_on_a_card() {
    let service = service();
    let clip = late_sound();
    let video = finished(&mut service.import(Arc::clone(&clip), ColorPolicy::default()).ok().unwrap()).unwrap();
    // What a card plays, and what a render of the clip from 0.5 s at normal speed holds.
    let card = finished(&mut service.import_soundtrack(clip).ok().unwrap()).unwrap();
    assert!(card.metadata.lead.abs_diff(2_000_000) < 50_000, "{}", card.metadata.lead);
    assert!(card.metadata.duration_us.abs_diff(4_000_000) < 80_000, "{}", card.metadata.duration_us);
    let heard = finished(&mut service.pcm(&card, 0, 4_000_000).unwrap()).unwrap();
    assert!(loudest(heard.samples(), 96_000.0, 0.0, 1.9) < 100, "silent until the sound starts");
    assert!(loudest(heard.samples(), 96_000.0, 2.1, 3.9) > 1000);
    let across = finished(&mut service.pcm(&card, 1_900_000, 1_000_000).unwrap()).unwrap();
    assert_eq!(across.frames(), 48_000);
    assert!(loudest(across.samples(), 96_000.0, 0.0, 0.05) < 100 && loudest(across.samples(), 96_000.0, 0.2, 0.9) > 1000);
    for (in_us, speed, tone) in [(0, 1000, 2.0), (500_000, 1000, 1.5), (0, 2000, 1.0)] {
        let whole = ComposeClip::new(video.clone(), in_us, video.metadata.duration_us).unwrap().with_speed(speed).unwrap();
        let spec = ComposeSpec::new(64, 48, (10, 1), [0, 0, 0], vec![whole]).unwrap();
        let render = finished(&mut service.compose(spec).unwrap()).unwrap();
        let sound = finished(&mut service.import_soundtrack(all_bytes(&service, &render)).ok().unwrap()).unwrap();
        let heard = finished(&mut service.pcm(&sound, 0, 4_000_000).unwrap()).unwrap();
        assert!(loudest(heard.samples(), 96_000.0, 0.0, tone - 0.1) < 100, "from {in_us} at {speed}: silent before {tone} s");
        assert!(loudest(heard.samples(), 96_000.0, tone + 0.1, tone + 0.8) > 1000, "from {in_us} at {speed}: heard after {tone} s");
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_a_cut_without_sound_joins_cuts_with_sound() {
    let service = service();
    let video = finished(&mut service.import(late_sound(), ColorPolicy::default()).ok().unwrap()).unwrap();
    let cut = |from_ms: u64, to_ms: u64| ComposeClip::new(video.clone(), from_ms * 1000, to_ms * 1000).unwrap();
    // The clip's sound starts at 2 s: 0-1.5 s is silent, and 2.5-3.5 s is heard all through.
    let (silent, heard) = (cut(0, 1500), cut(2500, 3500));
    let faded = |clip: &ComposeClip| clip.clone().with_transition(500_000).unwrap();
    let slow = silent.clone().with_speed(500).unwrap();
    let muted = heard.clone().with_volume(1000, true).unwrap();
    let on = |clip: &ComposeClip, at: u64| vec![(clip.clone(), at)];
    let cases = [
        ("silent first", vec![silent.clone(), heard.clone()], vec![], [(0.0, 1.4, false), (1.6, 2.4, true)].as_slice()),
        ("silent between", vec![heard.clone(), silent.clone(), heard.clone()], vec![], &[(0.1, 0.9, true), (1.1, 2.4, false), (2.6, 3.4, true)]),
        ("silent last", vec![heard.clone(), silent.clone()], vec![], &[(0.1, 0.9, true), (1.1, 2.4, false)]),
        ("silent twice", vec![silent.clone(), silent.clone(), heard.clone()], vec![], &[(0.0, 2.9, false), (3.1, 3.9, true)]),
        ("silent and slowed", vec![slow, heard.clone()], vec![], &[(0.0, 2.9, false), (3.1, 3.9, true)]),
        ("silent into a dissolve", vec![faded(&silent), heard.clone()], vec![], &[(0.0, 0.9, false), (1.6, 1.9, true)]),
        ("silent on a layer", vec![heard.clone(), heard.clone()], on(&silent, 500_000), &[(0.1, 0.9, true), (1.1, 1.9, true)]),
        (
            "under a muted layer",
            vec![heard.clone(), silent.clone(), heard.clone()],
            on(&muted, 500_000),
            &[(0.1, 0.9, true), (1.1, 2.4, false), (2.6, 3.4, true)],
        ),
        ("silent under a layer", vec![silent.clone(), silent.clone()], on(&heard, 1_500_000), &[(0.0, 1.4, false), (1.6, 2.4, true), (2.6, 2.9, false)]),
    ];
    for (name, clips, layers, levels) in cases {
        let spec = ComposeSpec::new(64, 48, (10, 1), [0, 0, 0], clips).unwrap().with_layers(layers).unwrap();
        let length = spec.duration_us();
        let render = finished(&mut service.compose(spec).unwrap()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let sound = finished(&mut service.import_soundtrack(all_bytes(&service, &render)).ok().unwrap()).unwrap();
        assert!(sound.metadata.duration_us.abs_diff(length) < 60_000, "{name}: {} of {length} µs", sound.metadata.duration_us);
        let samples = finished(&mut service.pcm(&sound, 0, length).unwrap()).unwrap();
        for (from, to, tone) in levels {
            let level = loudest(samples.samples(), 96_000.0, *from, *to);
            assert!(if *tone { level > 1000 } else { level < 100 }, "{name}: {level} from {from} s to {to} s");
        }
    }
    drop((video, silent, heard, muted));
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
/// 400 seconds of picture with a stereo tone until 5 s and from 380 s, and nothing recorded between.
/// At 48 kHz that is just more silence than FFmpeg may hold in memory; at 44.1 kHz it would fit.
fn paused_sound() -> Arc<[u8]> {
    let tone = "color=gray:s=64x48:r=2:d=400[v];aevalsrc=0.3*sin(880*PI*t)|0.3*sin(1320*PI*t):s=48000:d=400,aselect='lt(t,5)+gte(t,380)'[a]";
    let mut args = vec!["-filter_complex", tone, "-map", "[v]", "-map", "[a]"];
    args.extend(["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
    made(&args)
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_sound_after_a_long_pause_is_heard_where_it_was() {
    let service = service();
    let clip = paused_sound();
    let video = finished(&mut service.import(Arc::clone(&clip), ColorPolicy::default()).ok().unwrap()).unwrap();
    let level = |sound: &AudioAsset, second: u64| {
        let heard = finished(&mut service.pcm(sound, second * 1_000_000, 1_000_000).unwrap()).unwrap();
        assert!(heard.frames().abs_diff(48_000) <= 48, "{second} s: {} frames", heard.frames());
        loudest(heard.samples(), 96_000.0, 0.1, 0.9)
    };
    // The card: a pause isn't the end of the sound, and what comes after it isn't early.
    let card = finished(&mut service.import_soundtrack(clip).ok().unwrap()).unwrap();
    for (second, tone) in [(3, true), (7, false), (200, false), (378, false), (382, true)] {
        assert_eq!(level(&card, second) > 5000, tone, "the card at {second} s");
    }
    let over = finished(&mut service.pcm(&card, 378_000_000, 4_000_000).unwrap()).unwrap();
    assert!(loudest(over.samples(), 96_000.0, 0.0, 1.9) < 100 && loudest(over.samples(), 96_000.0, 2.1, 3.9) > 5000, "across the pause's end");
    let wave = finished(&mut service.waveform(&card, 80).unwrap()).unwrap();
    // The tone's last whole frame runs a little into the second slice, which is why it isn't looked at.
    assert!(wave.peaks.iter().enumerate().all(|(i, p)| i == 1 || (*p > 40) == (i == 0 || i >= 76)), "{:?}", wave.peaks);
    // A render of all of it, of the part from inside the pause, and of a part with no sound at all.
    for (in_s, out_s, tones) in [(0, 400, [4, 382].as_slice()), (10, 400, &[372]), (100, 230, &[]), (100, 104, &[])] {
        let part = ComposeClip::new(video.clone(), in_s * 1_000_000, out_s * 1_000_000).unwrap();
        let spec = ComposeSpec::new(64, 48, (2, 1), [0, 0, 0], vec![part]).unwrap().with_quality(Quality::Draft);
        let render = finished(&mut service.compose(spec).unwrap()).unwrap();
        let sound = finished(&mut service.import_soundtrack(all_bytes(&service, &render)).ok().unwrap()).unwrap();
        let length = out_s - in_s;
        assert!(sound.metadata.duration_us.abs_diff(length * 1_000_000) < 600_000, "from {in_s} s: {}", sound.metadata.duration_us);
        for second in tones {
            assert!(level(&sound, *second) > 5000, "from {in_s} s: heard at {second} s");
        }
        for second in [6, 62, 130, 200, 330, 368].into_iter().filter(|s| s + 2 < length) {
            assert!(level(&sound, second) < 100, "from {in_s} s: silent at {second} s");
        }
    }
    // Joined to another cut, at its own speed and faster, each sound still lasts as long as its picture.
    for (speed, tones, quiet) in [(1000, [372, 391], [130, 368]), (2000, [187, 196], [62, 180])] {
        let long = ComposeClip::new(video.clone(), 10_000_000, 400_000_000).unwrap().with_speed(speed).unwrap();
        let next = ComposeClip::new(video.clone(), 0, 4_000_000).unwrap();
        let spec = ComposeSpec::new(64, 48, (2, 1), [0, 0, 0], vec![long, next]).unwrap().with_quality(Quality::Draft);
        let length = spec.duration_us();
        let render = finished(&mut service.compose(spec).unwrap()).unwrap();
        let sound = finished(&mut service.import_soundtrack(all_bytes(&service, &render)).ok().unwrap()).unwrap();
        assert!(sound.metadata.duration_us.abs_diff(length) < 600_000, "at {speed}: {} of {length} µs", sound.metadata.duration_us);
        for second in tones {
            assert!(level(&sound, second) > 5000, "at {speed}: heard at {second} s");
        }
        for second in quiet {
            assert!(level(&sound, second) < 100, "at {speed}: silent at {second} s");
        }
    }
    drop((video, card));
    assert!(service.begin_shutdown().wait_blocking(Duration::from_secs(10)).is_ok());
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_a_phone_clip_is_upright_and_its_white_is_white() {
    let service = service();
    // Full-range 4:2:0 tagged as phones do, top half white and bottom half black, held upright.
    let clip = made(&[
        "-f",
        "lavfi",
        "-i",
        "color=white:s=64x64:r=10:d=1,drawbox=y=32:h=32:color=black:t=fill,scale=out_range=pc:out_color_matrix=bt470bg,format=yuvj420p,setparams=range=pc:color_primaries=bt470bg:color_trc=smpte170m:colorspace=bt470bg",
        "-c:v",
        "libx264",
        "-preset",
        "ultrafast",
        "-x264-params",
        "fullrange=on:colorprim=bt470bg:transfer=smpte170m:colormatrix=bt470bg",
    ]);
    let video = finished(&mut service.import(clip, ColorPolicy::RequireDeclared).ok().unwrap()).unwrap();
    assert!(video.metadata.color.full_range);
    let sample = |asset: &VideoAsset| {
        let frame = finished(&mut service.frame(asset, FrameRequest::new(500_000, 64, 64).unwrap()).unwrap()).unwrap();
        let at = |y: usize| frame.pixels().get((y * 64 + 32) * 4..(y * 64 + 32) * 4 + 3).unwrap().to_vec();
        (at(8), at(56))
    };
    let (white, black) = sample(&video);
    assert!(white.iter().all(|v| *v >= 250) && black.iter().all(|v| *v <= 5), "{white:?} {black:?}");
    let spec = ComposeSpec::new(64, 64, (10, 1), [0, 0, 0], vec![ComposeClip::new(video, 0, 1_000_000).unwrap()]).unwrap();
    let render = finished(&mut service.compose(spec).unwrap()).unwrap();
    let (white, black) = sample(render.asset());
    assert!(white.iter().all(|v| *v >= 245) && black.iter().all(|v| *v <= 10), "rendered: {white:?} {black:?}");
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_a_render_says_how_far_it_is_and_a_failure_says_why() {
    let service = service();
    let clip = made(&["-f", "lavfi", "-i", "testsrc2=s=640x480:r=30:d=8", "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]);
    let video = finished(&mut service.import(clip, ColorPolicy::default()).ok().unwrap()).unwrap();
    let spec = ComposeSpec::new(1280, 720, (30, 1), [0, 0, 0], vec![ComposeClip::new(video, 0, 8_000_000).unwrap()]).unwrap();
    let mut job = service.compose(spec).unwrap();
    let mut seen = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(240);
    while job.try_result().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        seen.extend(job.progress());
        thread::sleep(Duration::from_millis(20));
    }
    seen.dedup();
    assert!(seen.is_sorted() && seen.iter().any(|p| *p > 0.0 && *p < 1.0), "{seen:?}");
    assert_eq!((job.progress(), job.detail()), (Some(1.0), None));
    // An MP4 cut off before its index.
    let mut broken = made(&["-f", "lavfi", "-i", "color=red:s=64x48:d=1", "-c:v", "libx264", "-pix_fmt", "yuv420p"]).to_vec();
    broken.truncate(broken.len() / 2);
    let mut job = service.import(Arc::from(broken), ColorPolicy::default()).ok().unwrap();
    assert_eq!(finished(&mut job).err(), Some(VideoError::Process));
    let detail = job.detail().unwrap();
    assert!(detail.contains("moov atom not found") && !detail.contains('/'), "{detail}");
}
/// Where `name` first shows in a file: an MP4's boxes carry their names in the open.
fn position(bytes: &[u8], name: &[u8]) -> usize {
    bytes.windows(name.len()).position(|w| w == name).unwrap()
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_an_mp4_is_written_by_an_encoder_that_works_here_and_reads_back() {
    let service = service();
    let clip = wait(&mut service.import(Arc::from(generated("a", "640x360", "2", true, false)), ColorPolicy::default()).ok().unwrap()).unwrap();
    // A size video hardware takes, at a rate that isn't whole, and one it may refuse.
    for (size, fps, quality) in [((640, 360), (30_000, 1001), Quality::Standard), ((16, 16), (10, 1), Quality::Draft)] {
        let clips = vec![ComposeClip::new(clip.clone(), 0, 2_000_000).unwrap()];
        let spec = ComposeSpec::new(size.0, size.1, fps, [0; 3], clips).unwrap().with_quality(quality).with_format(VideoFormat::Mp4);
        let made = finished(&mut service.compose(spec).unwrap()).unwrap();
        let bytes = all_bytes(&service, &made);
        assert_eq!(crate::sniff(&bytes).unwrap().mime, VideoFormat::Mp4.mime());
        assert!(position(&bytes, b"moov") < position(&bytes, b"mdat"), "the index comes first");
        assert!(position(&bytes, b"avc1") > 0 && position(&bytes, b"mp4a") > 0);
        // What was sealed can be cut again, like any video taken in.
        let again = wait(&mut service.import(bytes, ColorPolicy::RequireDeclared).ok().unwrap()).unwrap();
        for m in [made.asset().metadata(), again.metadata()] {
            assert!(m.has_audio());
            assert!(m.duration_us.abs_diff(2_000_000) < 120_000, "{size:?}: {} µs", m.duration_us);
        }
        let wanted = FrameRequest::new(1_000_000, size.0, size.1).unwrap();
        let before = wait(&mut service.frame(&clip, wanted).unwrap()).unwrap();
        let after = wait(&mut service.frame(made.asset(), wanted).unwrap()).unwrap();
        assert_eq!((after.width, after.height), size);
        if size.0 > 16 {
            let off: u64 = before.pixels().iter().zip(after.pixels()).map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
            assert!(off / (before.pixels().len() as u64) < 12, "the picture and its colors stay: {off}");
        }
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_every_h264_encoder_this_ffmpeg_offers_and_can_start_writes_an_mp4() {
    let mut ctx = isolated_context();
    ctx.config.tools.ffmpeg = crate::video_test_tool("NODECRAFT_VIDEO_TEST_FFMPEG").unwrap();
    let (cancel, deadline) = (Arc::new(AtomicBool::new(false)), Instant::now() + Duration::from_secs(60));
    let mut worked = Vec::new();
    for encoder in output::H264 {
        // One that isn't in this build, or finds no hardware, fails its trial and is passed over.
        if ctx.try_h264(encoder, (640, 360), &cancel, deadline).is_ok() {
            worked.push(encoder);
        }
    }
    eprintln!("working H.264 encoders: {worked:?}");
    assert!(!worked.is_empty());
    assert_eq!(ctx.h264((640, 360), &cancel, deadline), Ok(worked[0]));
    let spawned = ctx.control.counters.spawned.load(Ordering::Relaxed);
    assert_eq!(ctx.h264((640, 360), &cancel, deadline), Ok(worked[0]));
    assert_eq!(ctx.control.counters.spawned.load(Ordering::Relaxed), spawned, "a working encoder is tried once a size");
    fs::remove_dir_all(&ctx.dir).unwrap();
}
fn frames_of(service: &VideoService, asset: &VideoAsset, times: &[u64], side: u32) -> Result<Vec<VideoFrame>> {
    let mut stream = service.frames(asset, FramesRequest::new(times.to_vec(), side, side).unwrap())?;
    let (mut got, deadline) = (Vec::new(), Instant::now() + Duration::from_secs(60));
    loop {
        match stream.try_next()? {
            NextFrame::Frame(frame) => got.push(frame),
            NextFrame::Wait => thread::sleep(Duration::from_millis(2)),
            NextFrame::End => return Ok(got),
        }
        assert!(Instant::now() < deadline);
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_many_frames_from_one_run_are_the_frames_asked_for_one_by_one() {
    let service = service();
    let card = |rate: &str, more: &[&str]| {
        let source = format!("testsrc2=size=96x64:rate={rate}:duration=3");
        let mut args = vec!["-f", "lavfi", "-i", source.as_str(), "-pix_fmt", "yuv420p"];
        args.extend(more);
        made(&args)
    };
    let x264 = ["-c:v", "libx264", "-g", "25", "-bf", "2"];
    let uneven = ["-vf", "select='not(mod(n\\,7))+gt(n\\,40)'", "-fps_mode", "vfr", "-c:v", "libx264"];
    let clips: [(&str, Arc<[u8]>); 4] = [
        ("whole rate, B-frames", card("25", &x264)),
        ("30000/1001", card("30000/1001", &x264)),
        ("a rate that comes and goes", card("25", &uneven)),
        // Turned, stretched, uneven, and starting five seconds in.
        ("nonzero start", Arc::from(authored_input(false, true))),
    ];
    for (what, bytes) in clips {
        let asset = wait(&mut service.import(bytes, ColorPolicy::default()).ok().unwrap()).unwrap();
        let end = asset.metadata().duration_us;
        // Every 25th of a second, then twice the same time, sparser times and the very end.
        let mut times: Vec<u64> = (5..45).map(|i| i * 40_000).filter(|t| *t < end).collect();
        times.extend([end / 2, end / 2, end * 3 / 5, end * 4 / 5]);
        times.sort_unstable();
        let one =
            |time| wait(&mut service.frame(&asset, FrameRequest::new(time, 64, 64).unwrap()).unwrap()).unwrap_or_else(|e| panic!("{what} at {time}: {e}"));
        let singly: Vec<VideoFrame> = times.iter().map(|t| one(*t)).collect();
        let before = service.statistics().0;
        let together = frames_of(&service, &asset, &times, 64).unwrap();
        assert!(service.statistics().0 - before <= 3, "{what}: one decode, after asking twice what FFmpeg has");
        assert_eq!(together.len(), times.len(), "{what}");
        for (a, b) in singly.iter().zip(&together) {
            assert_eq!((a.width, a.height, a.requested_time_us), (b.width, b.height, b.requested_time_us), "{what}");
            assert!(a.pixels() == b.pixels(), "{what}: the frame at {}", a.requested_time_us);
        }
        assert_eq!(frames_of(&service, &asset, &[end], 64).err(), Some(VideoError::NoFrame), "{what}");
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_a_dropped_stream_of_frames_stops_its_tool_and_keeps_nothing() {
    let service = service();
    let asset = wait(&mut service.import(Arc::from(generated("a", "640x360", "3", false, false)), ColorPolicy::default()).ok().unwrap()).unwrap();
    let (idle, _, _, _) = service.usage().unwrap();
    for wait_for_one in [false, true] {
        let mut stream = service.frames(&asset, FramesRequest::new((0..30).map(|i| i * 100_000).collect(), 640, 640).unwrap()).unwrap();
        while wait_for_one && !matches!(stream.try_next().unwrap(), NextFrame::Frame(_)) {
            thread::sleep(Duration::from_millis(2));
        }
        drop(stream);
        let deadline = Instant::now() + Duration::from_secs(10);
        while service.usage().unwrap().0 != idle {
            assert!(Instant::now() < deadline, "{:?} of {idle}", service.usage());
            thread::sleep(Duration::from_millis(5));
        }
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_keyframes_are_found() {
    let service = service();
    for webm in [false, true] {
        let codec = if webm { ["-c:v", "libvpx-vp9", "-deadline", "realtime"] } else { ["-c:v", "libx264", "-bf", "2"] };
        let mut args = vec!["-f", "lavfi", "-i", "testsrc2=size=64x48:rate=10:duration=3", "-pix_fmt", "yuv420p", "-force_key_frames", "expr:gte(t,n_forced)"];
        args.extend(codec);
        args.extend(["-f", if webm { "webm" } else { "mp4" }]);
        let asset = wait(&mut service.import(made(&args), ColorPolicy::default()).ok().unwrap()).unwrap();
        let found = wait(&mut service.keyframes(&asset).unwrap()).unwrap();
        for second in [0u64, 1_000_000, 2_000_000] {
            assert!(found.iter().any(|t| t.abs_diff(second) < 1000), "webm {webm}: {found:?}");
        }
        assert!(found.len() <= 5, "webm {webm}: {found:?}");
    }
}
#[test]
#[ignore = "explicit installed tools only"]
fn actual_sound_is_played_backwards_with_its_pictures() {
    let service = service();
    // Silence, then a tone from 2 s to the end at 4 s.
    let source = wait(&mut service.import(late_sound(), ColorPolicy::default()).ok().unwrap()).unwrap();
    for format in [VideoFormat::WebM, VideoFormat::Mp4] {
        for (there_first, total) in [(false, 40), (true, 78)] {
            let spec = RenderSpec::new(64, 48, (10, 1), total, [0; 3]).unwrap().with_format(format);
            let (mut sender, mut job) = service.render(spec).unwrap();
            for index in 0..total {
                let mut packet = FramePacket { index, rgba: Arc::from([200u8, 0, 0, 255].repeat(64 * 48)) };
                while let Err(refused) = sender.try_send(packet) {
                    assert_eq!(refused.error, VideoError::Busy);
                    packet = refused.packet;
                    thread::sleep(Duration::from_millis(2));
                }
            }
            assert!(sender.finish().is_ok());
            let silent = finished(&mut job).unwrap();
            assert!(!silent.asset().metadata().has_audio());
            let made = finished(&mut service.with_sound(&silent, &source, Backwards::new(40, (10, 1), there_first).unwrap()).unwrap()).unwrap();
            assert_eq!((made.format(), made.frames()), (format, total));
            let heard = wait(&mut service.import_soundtrack(all_bytes(&service, &made)).ok().unwrap()).unwrap();
            let pcm = |from: u64| wait(&mut service.pcm(&heard, from, 3_900_000).unwrap()).unwrap();
            let loud = |samples: &[i16], from: f64, to: f64| loudest(samples, 96_000.0, from, to);
            let first = pcm(0);
            if there_first {
                // Silence, the tone on the way there and back in one piece, and silence again.
                assert!(loud(first.samples(), 0.0, 1.9) < 300 && loud(first.samples(), 2.1, 3.8) > 2000);
                let rest = pcm(3_900_000);
                assert!(loud(rest.samples(), 0.0, 1.7) > 2000 && loud(rest.samples(), 2.1, 3.7) < 300);
            } else {
                assert!(loud(first.samples(), 0.0, 1.9) > 2000 && loud(first.samples(), 2.1, 3.8) < 300, "{format:?}");
            }
            assert!(heard.metadata().duration_us.abs_diff(u64::from(total) * 100_000) < 150_000, "{format:?} {total}: {}", heard.metadata().duration_us);
        }
    }
    // A video with no sound, or one too long to hold, isn't taken.
    assert!(Backwards::new(0, (10, 1), false).is_err());
    let made = wait(&mut service.import(Arc::from(generated("a", "64x48", "1", false, false)), ColorPolicy::default()).ok().unwrap()).unwrap();
    assert!(!made.metadata().has_audio());
}
