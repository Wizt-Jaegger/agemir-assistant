use std::path::PathBuf;
use std::time::{Duration, Instant};

use emi_core::{
    CliOutput, DesktopBackend, InstalledApp, MediaAction, MediaPlayerTarget, RunningApp,
};
use emi_platform::{
    probe_path, run_cli_direct, select_mpris_player, select_mpris_player_index, MockCall,
    MockPlatform, MprisPlayerInfo,
};

#[test]
fn test_cli_exec_no_shell_injection_and_timeout() {
    let cwd = std::env::temp_dir();

    #[cfg(unix)]
    let (program, args) = ("echo", vec!["; echo pwned".to_string()]);
    #[cfg(windows)]
    let temp_script = cwd.join(format!("emi-echo-{}.ps1", std::process::id()));
    #[cfg(windows)]
    std::fs::write(&temp_script, "param($x) Write-Output $x\n").expect("write temp ps1");
    #[cfg(windows)]
    let (program, args) = (
        "powershell",
        vec![
            "-NoProfile".to_string(),
            "-File".to_string(),
            temp_script.display().to_string(),
            "; echo pwned".to_string(),
        ],
    );

    assert!(probe_path(program).is_some(), "expected {program} on PATH");
    let out = run_cli_direct(program, &args, &cwd, Duration::from_secs(5))
        .expect("direct echo should succeed");
    #[cfg(windows)]
    let _ = std::fs::remove_file(&temp_script);
    assert_eq!(out.exit_code, Some(0));
    assert_eq!(out.stdout.trim(), "; echo pwned");
    assert!(out.stderr.is_empty());

    // Timeout kills slow process quickly.
    #[cfg(unix)]
    let (sleep_prog, sleep_args) = ("sleep", vec!["5".to_string()]);
    #[cfg(windows)]
    let (sleep_prog, sleep_args) = (
        "powershell",
        vec![
            "-NoProfile".to_string(),
            "-Command".to_string(),
            "Start-Sleep -Seconds 5".to_string(),
        ],
    );

    let start = Instant::now();
    let err = run_cli_direct(sleep_prog, &sleep_args, &cwd, Duration::from_millis(200))
        .expect_err("slow process must time out");
    assert!(
        err.to_string().to_lowercase().contains("timed out")
            || err.to_string().to_lowercase().contains("timeout"),
        "unexpected timeout error: {err}"
    );
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "timeout took too long: {:?}",
        start.elapsed()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn test_freedesktop_trash_moves_and_writes_trashinfo() {
    use emi_platform::move_to_trash_in;
    use std::fs;

    let unique = format!(
        "emi-trash-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let base = std::env::temp_dir().join(unique);
    let data_home = base.join("xdg_data");
    let trash_root = data_home.join("Trash");
    let src_dir = base.join("files with spaces");
    fs::create_dir_all(&src_dir).expect("create src dir");
    let src_file = src_dir.join("note #1.txt");
    fs::write(&src_file, "hello trash").expect("write src file");

    let trashed_path = move_to_trash_in(&src_file, &trash_root).expect("move to trash");
    assert!(!src_file.exists(), "source file should be moved");
    assert!(trashed_path.starts_with(trash_root.join("files")));
    assert_eq!(
        fs::read_to_string(&trashed_path).expect("read trashed"),
        "hello trash"
    );

    let trashed_name = trashed_path
        .file_name()
        .expect("file name")
        .to_string_lossy();
    let info_path = trash_root
        .join("info")
        .join(format!("{trashed_name}.trashinfo"));
    assert!(
        info_path.exists(),
        "expected trashinfo at {}",
        info_path.display()
    );

    let info = fs::read_to_string(&info_path).expect("read trashinfo");
    assert!(info.starts_with("[Trash Info]\n"), "bad header: {info}");
    assert!(info.contains("Path="), "missing Path=: {info}");
    assert!(
        info.contains("%20"),
        "expected percent-encoded spaces: {info}"
    );
    assert!(info.contains("%23"), "expected percent-encoded '#': {info}");
    assert!(
        info.contains("DeletionDate="),
        "missing DeletionDate=: {info}"
    );

    // Collision handling: trashing a second file with the same name must not overwrite the first.
    let src_file_2 = src_dir.join("note #1.txt");
    fs::write(&src_file_2, "second file").expect("write second src file");
    let trashed_path_2 = move_to_trash_in(&src_file_2, &trash_root).expect("move second file");
    assert_ne!(trashed_path, trashed_path_2);
    assert_eq!(
        fs::read_to_string(&trashed_path).expect("first intact"),
        "hello trash"
    );
    assert_eq!(
        fs::read_to_string(&trashed_path_2).expect("second intact"),
        "second file"
    );

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn test_mpris_player_selection_skips_ghost_nodes() {
    let ghost = MprisPlayerInfo {
        bus_name: "org.mpris.MediaPlayer2.chromium.instance123".to_string(),
        identity: "Chromium".to_string(),
        playback_status: "Stopped".to_string(),
        title: String::new(),
        artist: String::new(),
    };
    let paused_spotify = MprisPlayerInfo {
        bus_name: "org.mpris.MediaPlayer2.spotify".to_string(),
        identity: "Spotify".to_string(),
        playback_status: "Paused".to_string(),
        title: "Track A".to_string(),
        artist: "Artist A".to_string(),
    };
    let playing_browser = MprisPlayerInfo {
        bus_name: "org.mpris.MediaPlayer2.firefox.instance99".to_string(),
        identity: "Firefox".to_string(),
        playback_status: "Playing".to_string(),
        title: "Lo-fi Radio".to_string(),
        artist: "YT Music".to_string(),
    };
    let empty_bus = MprisPlayerInfo {
        bus_name: String::new(),
        identity: "Ghost".to_string(),
        playback_status: "Playing".to_string(),
        title: "Bad".to_string(),
        artist: "Node".to_string(),
    };
    let players = vec![ghost, paused_spotify, playing_browser, empty_bus];

    // Auto prefers Playing over Paused Spotify and skips ghosts.
    let picked = select_mpris_player(&players, MediaPlayerTarget::Auto).expect("auto pick");
    assert_eq!(picked.bus_name, "org.mpris.MediaPlayer2.firefox.instance99");

    // When nothing is Playing, Auto prefers Spotify over browser media.
    let paused_only = vec![
        players[0].clone(),
        MprisPlayerInfo {
            playback_status: "Paused".to_string(),
            ..players[2].clone()
        },
        players[1].clone(),
    ];
    let picked = select_mpris_player(&paused_only, MediaPlayerTarget::Auto).expect("paused auto");
    assert_eq!(picked.bus_name, "org.mpris.MediaPlayer2.spotify");

    // Explicit targets.
    assert_eq!(
        select_mpris_player(&players, MediaPlayerTarget::Spotify)
            .expect("spotify")
            .bus_name,
        "org.mpris.MediaPlayer2.spotify"
    );
    assert_eq!(
        select_mpris_player(&players, MediaPlayerTarget::Browser)
            .expect("browser")
            .bus_name,
        "org.mpris.MediaPlayer2.firefox.instance99"
    );
    assert_eq!(
        select_mpris_player(&players, MediaPlayerTarget::YtMusic)
            .expect("ytmusic")
            .bus_name,
        "org.mpris.MediaPlayer2.firefox.instance99"
    );

    // Only ghost nodes -> None.
    assert!(select_mpris_player(&players[..1], MediaPlayerTarget::Auto).is_none());
}

#[test]
fn test_mock_platform_records_all_actions() {
    let mock = MockPlatform::new()
        .with_installed_apps(vec![InstalledApp {
            name: "Firefox".to_string(),
            id: "firefox.desktop".to_string(),
        }])
        .with_running_apps(vec![RunningApp {
            name: "firefox".to_string(),
            pid: Some(42),
        }])
        .with_media_status("Playing: Song - Artist")
        .with_found_files(vec![PathBuf::from("/home/u/doc.txt")])
        .with_cli_output(CliOutput {
            exit_code: Some(0),
            stdout: "ok".to_string(),
            stderr: String::new(),
        });

    mock.open_app("Firefox").expect("open_app");
    mock.close_app("Firefox", false).expect("close_app");
    assert_eq!(mock.list_running_apps().expect("running").len(), 1);
    assert_eq!(mock.list_installed_apps().expect("installed").len(), 1);
    mock.set_volume(45).expect("set_volume");
    mock.set_mute(true).expect("set_mute");
    assert_eq!(mock.volume(), Some(45));
    assert_eq!(mock.muted(), Some(true));

    // Browser, Spotify, YT Music URLs + media controls.
    mock.open_url("https://example.com").expect("browser url");
    mock.open_url("spotify:search:daft%20punk")
        .expect("spotify uri");
    mock.open_url("https://music.youtube.com/search?q=lofi")
        .expect("ytmusic url");
    assert_eq!(
        mock.media_control(MediaAction::NowPlaying, MediaPlayerTarget::Spotify)
            .expect("now playing"),
        "Playing: Song - Artist"
    );
    mock.media_control(MediaAction::PlayPause, MediaPlayerTarget::Auto)
        .expect("play pause");
    mock.media_control(MediaAction::Next, MediaPlayerTarget::Browser)
        .expect("next");
    mock.media_control(MediaAction::Previous, MediaPlayerTarget::YtMusic)
        .expect("prev");

    // Files & VS Code & CLI.
    let dir = PathBuf::from("/home/u/docs");
    let file = PathBuf::from("/home/u/docs/a.rs");
    let renamed = PathBuf::from("/home/u/docs/b.rs");
    mock.open_folder(&dir).expect("open_folder");
    assert_eq!(
        mock.find_files("doc", &dir).expect("find_files"),
        vec![PathBuf::from("/home/u/doc.txt")]
    );
    mock.create_folder(&dir).expect("create_folder");
    mock.rename_path(&file, &renamed).expect("rename_path");
    mock.move_to_trash(&renamed).expect("move_to_trash");
    mock.vscode_open(&file, Some(12)).expect("vscode_open");
    let cli = mock
        .run_cli("git", &["status".to_string()], &dir)
        .expect("run_cli");
    assert_eq!(cli.stdout, "ok");

    let calls = mock.calls();
    assert_eq!(calls.len(), 20);
    assert_eq!(
        calls[0],
        MockCall::OpenApp {
            name: "Firefox".to_string()
        }
    );
    assert_eq!(calls[4], MockCall::SetVolume { level_pct: 45 });
    assert_eq!(calls[5], MockCall::SetMute { muted: true });
    assert_eq!(
        calls[7],
        MockCall::OpenUrl {
            url: "spotify:search:daft%20punk".to_string()
        }
    );
    assert_eq!(
        calls[8],
        MockCall::OpenUrl {
            url: "https://music.youtube.com/search?q=lofi".to_string()
        }
    );
    assert_eq!(
        calls[18],
        MockCall::VscodeOpen {
            path: file,
            line: Some(12)
        }
    );
    assert_eq!(
        calls[19],
        MockCall::RunCli {
            program: "git".to_string(),
            args: vec!["status".to_string()],
            cwd: dir
        }
    );
}

#[test]
fn test_mpris_player_selection_index_matches_tie_break() {
    let tied = vec![
        MprisPlayerInfo {
            bus_name: "org.mpris.MediaPlayer2.spotify".to_string(),
            identity: "Spotify".to_string(),
            playback_status: "Playing".to_string(),
            title: "Same Track".to_string(),
            artist: "Same Artist".to_string(),
        },
        MprisPlayerInfo {
            bus_name: "org.mpris.MediaPlayer2.spotify".to_string(),
            identity: "Spotify".to_string(),
            playback_status: "Playing".to_string(),
            title: "Same Track".to_string(),
            artist: "Same Artist".to_string(),
        },
    ];
    let idx = select_mpris_player_index(&tied, MediaPlayerTarget::Auto).expect("tie idx");
    assert_eq!(idx, 1);
    assert_eq!(
        select_mpris_player(&tied, MediaPlayerTarget::Auto),
        Some(&tied[idx])
    );
}

#[cfg(target_os = "linux")]
#[test]
fn test_open_folder_rejects_regular_file() {
    use emi_platform::linux::LinuxPlatform;
    use std::fs;

    let unique = format!(
        "emi-open-folder-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let file_path = std::env::temp_dir().join(unique);
    fs::write(&file_path, "not a directory").expect("write temp file");

    let err = LinuxPlatform::new()
        .open_folder(&file_path)
        .expect_err("open_folder must reject a regular file");
    assert!(
        err.to_string().contains("not a directory"),
        "unexpected error: {err}"
    );

    let _ = fs::remove_file(&file_path);
}
