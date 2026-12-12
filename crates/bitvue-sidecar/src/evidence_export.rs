//! `export_evidence_bundle` command backing -- writes a diagnostic evidence bundle (manifest,
//! env/version info, selection state, order type, backend fingerprint, warnings) to disk for all
//! 4 documented entry points (MainMenu, BottomBar's stand-in context menus, ContextMenu, and
//! CompareWorkspace's toolbar "Export Diff Bundle" button, wired 2026-08-19 once that UI stopped
//! being dead/excluded -- see `docs/DEVELOPMENT_PHASES.md`'s Phase 7.5/7.6 sections). Feeds
//! `frontend/utils/menu/creators/exportMenu.ts`'s already-defined but previously dead
//! `menu-export-evidence` item, plus `frontend/hooks/useExportEvidenceBundle.ts`'s per-caller
//! `workspace`/`mode` metadata (e.g. CompareWorkspace passes `"compare"`/`"diff"`).
//!
//! `bitvue_engine::export_evidence_bundle` (`export::evidence`) already writes real files -- this
//! is orchestration (sourcing `EvidenceBundleExportRequest`'s fields from `Core`/`StreamState`
//! and wire params), not new logic. Known scope narrowing inherited from the engine function
//! itself (not introduced here): `include_interaction_trace`/`include_logs` request flags exist
//! but nothing captures interaction traces or logs yet (see `evidence.rs`'s own doc);
//! `render_snapshots` (per-panel render state) requires frontend capture infrastructure that
//! doesn't exist yet, so this command always passes an empty slice -- the bundle's
//! `render_snapshots/` directory is simply omitted, which `export_evidence_bundle` already
//! handles via its own `!render_snapshots.is_empty()` guard.
//!
//! Screenshots ARE captured now (2026-08-11): the frontend calls Electron's `capturePage()` (via
//! `bitvue:captureScreenshot`, `bitvue-desktop/electron/main.ts`) and passes the resulting
//! `data:image/png;base64,...` string as `screenshot_data_url`, decoded here into raw PNG bytes
//! before reaching `export_evidence_bundle`. Optional -- a missing/malformed data URL just means
//! no screenshot in the bundle, not a failed export (matches the frontend's own best-effort
//! capture-failure handling in `useExportEvidenceBundle.ts`).
//!
//! `stream_fingerprint` is a real, reproducible hash (not a placeholder) of the currently open
//! stream A's file path + byte length, using this crate's own established
//! `DefaultHasher`-based fingerprinting convention (see `bitvue_engine::qp_heatmap`/
//! `timeline_cache` for the same pattern) -- not a cryptographic content hash, which would need a
//! new dependency for a use case (tamper-evidence, not cache-keying) this command doesn't need.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use bitvue_engine::parity_harness::OrderType;
use bitvue_engine::{
    export_evidence_bundle, Core, EntityRef, EvidenceBundleExportRequest, SelectionSnapshot,
    StreamId,
};
use bitvue_protocol::{Request, Response, WireError, WireErrorCode};

fn default_workspace() -> String {
    "player".to_string()
}

fn default_mode() -> String {
    "normal".to_string()
}

fn default_order_type() -> OrderType {
    OrderType::Display
}

#[derive(serde::Deserialize)]
struct ExportEvidenceBundleParams {
    output_dir: String,
    #[serde(default = "default_workspace")]
    workspace: String,
    #[serde(default = "default_mode")]
    mode: String,
    #[serde(default = "default_order_type")]
    order_type: OrderType,
    #[serde(default)]
    selected_entity: Option<EntityRef>,
    #[serde(default)]
    selected_byte_range: Option<(u64, u64)>,
    /// `data:image/png;base64,...` from the frontend's `captureScreenshot()`, or `None` if the
    /// capture failed/was skipped -- see this module's doc.
    #[serde(default)]
    screenshot_data_url: Option<String>,
}

/// Decodes a `data:image/png;base64,<data>` string into raw PNG bytes. Returns `None` (rather
/// than erroring) on any malformed input -- a screenshot is a nice-to-have bundle artifact, not
/// something that should fail the whole export over a decode error. An empty body is no
/// screenshot either: Electron's `capturePage()` on a minimized window gives an empty image whose
/// `toPNG()` is empty, and writing that would leave a 0-byte "PNG" in the bundle (#751).
fn decode_screenshot_data_url(data_url: &str) -> Option<Vec<u8>> {
    let b64 = data_url.strip_prefix("data:image/png;base64,")?;
    STANDARD.decode(b64).ok().filter(|bytes| !bytes.is_empty())
}

/// Real, reproducible fingerprint of stream A's currently open file (path + byte length) --
/// empty string if no stream is open, matching `EvidenceBundleExportRequest::default()`.
fn stream_fingerprint(core: &Core) -> String {
    let stream_state = core.get_stream(StreamId::A);
    let state = stream_state.read();
    let Some(path) = state.file_path.as_ref() else {
        return String::new();
    };
    let len = state.byte_cache.as_ref().map(|c| c.len()).unwrap_or(0);
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    len.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn export_evidence_bundle_command(core: &Core, request: &Request) -> Response {
    let params: ExportEvidenceBundleParams = match crate::command_support::parse_params(request) {
        Ok(p) => p,
        Err(response) => return response,
    };

    let fingerprint = stream_fingerprint(core);
    let selection_state = SelectionSnapshot {
        selected_entity: params.selected_entity,
        selected_byte_range: params.selected_byte_range,
        order_type: params.order_type,
    };

    let screenshots: Vec<Vec<u8>> = params
        .screenshot_data_url
        .as_deref()
        .and_then(decode_screenshot_data_url)
        .into_iter()
        .collect();

    let bundle_request = EvidenceBundleExportRequest {
        output_dir: std::path::PathBuf::from(params.output_dir),
        include_screenshots: !screenshots.is_empty(),
        include_render_snapshots: false,
        include_interaction_trace: false,
        include_logs: false,
        stream_fingerprint: fingerprint,
        selection_state,
        workspace: params.workspace,
        mode: params.mode,
        order_type: params.order_type,
    };

    let result = export_evidence_bundle(&bundle_request, &[], &screenshots);
    if !result.success {
        return Response::failure(
            request.id,
            WireError {
                code: WireErrorCode::Internal,
                message: result.error.unwrap_or_else(|| "export failed".to_string()),
                offset: None,
            },
        );
    }

    Response::success(request.id, serde_json::json!(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitvue_engine::Core;

    /// #752 through the command: two exports into one folder right after each other (very
    /// likely the same second) answer with two different bundle paths, both on disk, the
    /// second one's `files_created` exactly its own directory's files.
    #[test]
    fn two_exports_into_one_folder_answer_with_two_bundles() {
        let core = Core::new();
        let dir = tempfile::tempdir().unwrap();
        let call = |id: u32| {
            let response = export_evidence_bundle_command(
                &core,
                &Request {
                    id,
                    method: "export_evidence_bundle".to_string(),
                    params: serde_json::json!({
                        "output_dir": dir.path().to_string_lossy(),
                        "workspace": "player",
                        "mode": "normal",
                        "order_type": "display",
                    }),
                },
            );
            assert!(response.ok, "{response:?}");
            response.result.unwrap()
        };
        let (first, second) = (call(1), call(2));
        let (a, b) = (
            first["bundle_path"].as_str().unwrap(),
            second["bundle_path"].as_str().unwrap(),
        );
        assert_ne!(a, b);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        let files = second["files_created"].as_array().unwrap().len();
        assert_eq!(std::fs::read_dir(b).unwrap().count(), files);
        assert_eq!(std::fs::read_dir(a).unwrap().count(), files);
    }

    #[test]
    fn export_evidence_bundle_writes_real_files_to_a_temp_dir() {
        let core = Core::new();
        let temp = std::env::temp_dir().join(format!("bitvue_evidence_test_{:016x}", {
            let mut h = DefaultHasher::new();
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                .hash(&mut h);
            h.finish()
        }));

        let request = Request {
            id: 1,
            method: "export_evidence_bundle".to_string(),
            params: serde_json::json!({
                "output_dir": temp.to_string_lossy(),
                "workspace": "player",
                "mode": "normal",
                "order_type": "display",
            }),
        };
        let response = export_evidence_bundle_command(&core, &request);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["success"], true);
        let bundle_path = result["bundle_path"].as_str().unwrap();
        assert!(std::path::Path::new(bundle_path)
            .join("bundle_manifest.json")
            .exists());
        assert!(std::path::Path::new(bundle_path)
            .join("selection_state.json")
            .exists());

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn export_evidence_bundle_writes_a_real_screenshot_when_given_a_data_url() {
        let core = Core::new();
        let temp = std::env::temp_dir().join(format!("bitvue_evidence_screenshot_test_{:016x}", {
            let mut h = DefaultHasher::new();
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                .hash(&mut h);
            h.finish()
        }));

        // Doesn't need to be a real decodable PNG for this test -- only that the exact bytes
        // survive the base64-decode -> file-write round trip unmodified.
        let fake_png_bytes = b"\x89PNG\r\n\x1a\nnot a real png, just recognizable bytes";
        let data_url = format!("data:image/png;base64,{}", STANDARD.encode(fake_png_bytes));

        let request = Request {
            id: 3,
            method: "export_evidence_bundle".to_string(),
            params: serde_json::json!({
                "output_dir": temp.to_string_lossy(),
                "workspace": "player",
                "mode": "normal",
                "order_type": "display",
                "screenshot_data_url": data_url,
            }),
        };
        let response = export_evidence_bundle_command(&core, &request);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        assert_eq!(result["success"], true);
        let bundle_path = result["bundle_path"].as_str().unwrap();
        let screenshot_path =
            std::path::Path::new(bundle_path).join("screenshots/screenshot_0000.png");
        assert!(screenshot_path.exists(), "expected a real screenshot file");
        let written_bytes = std::fs::read(&screenshot_path).unwrap();
        assert_eq!(written_bytes, fake_png_bytes);

        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn export_evidence_bundle_without_a_screenshot_url_omits_the_screenshots_dir() {
        let core = Core::new();
        let temp =
            std::env::temp_dir().join(format!("bitvue_evidence_no_screenshot_test_{:016x}", {
                let mut h = DefaultHasher::new();
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
                    .hash(&mut h);
                h.finish()
            }));

        let request = Request {
            id: 4,
            method: "export_evidence_bundle".to_string(),
            params: serde_json::json!({
                "output_dir": temp.to_string_lossy(),
                "workspace": "player",
                "mode": "normal",
                "order_type": "display",
            }),
        };
        let response = export_evidence_bundle_command(&core, &request);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        let bundle_path = result["bundle_path"].as_str().unwrap();
        assert!(
            !std::path::Path::new(bundle_path)
                .join("screenshots")
                .exists(),
            "no screenshot_data_url was given, screenshots/ shouldn't exist"
        );

        let _ = std::fs::remove_dir_all(&temp);
    }

    /// An empty data URL body is no screenshot: the export succeeds without `screenshots/` and
    /// does not list a screenshot file (#751).
    #[test]
    fn export_evidence_bundle_with_an_empty_screenshot_body_omits_the_screenshots_dir() {
        assert_eq!(decode_screenshot_data_url("data:image/png;base64,"), None);
        assert_eq!(
            decode_screenshot_data_url("data:image/png;base64,AA=="),
            Some(vec![0])
        );

        let temp = tempfile::tempdir().unwrap();
        let request = Request {
            id: 5,
            method: "export_evidence_bundle".to_string(),
            params: serde_json::json!({
                "output_dir": temp.path(),
                "screenshot_data_url": "data:image/png;base64,",
            }),
        };
        let response = export_evidence_bundle_command(&Core::new(), &request);
        assert!(response.ok, "expected ok response, got {response:?}");
        let result = response.result.unwrap();
        let bundle_path = std::path::Path::new(result["bundle_path"].as_str().unwrap());
        assert!(!bundle_path.join("screenshots").exists());
        let files = result["files_created"].as_array().unwrap();
        assert!(
            files.iter().all(|f| !f.to_string().contains("screenshot")),
            "{files:?}"
        );
    }

    #[test]
    fn export_evidence_bundle_missing_output_dir_param_is_invalid_data() {
        let core = Core::new();
        let request = Request {
            id: 2,
            method: "export_evidence_bundle".to_string(),
            params: serde_json::json!({}),
        };
        let response = export_evidence_bundle_command(&core, &request);
        assert!(!response.ok);
        assert_eq!(response.error.unwrap().code, WireErrorCode::InvalidData);
    }

    fn export(core: &Core, params: serde_json::Value) -> Response {
        export_evidence_bundle_command(
            core,
            &Request {
                id: 9,
                method: "export_evidence_bundle".to_string(),
                params,
            },
        )
    }

    fn read_json(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    const METADATA_FILES: [&str; 7] = [
        "bundle_manifest.json",
        "env.json",
        "version.json",
        "selection_state.json",
        "order_type.json",
        "backend_fingerprint.json",
        "warnings.json",
    ];

    /// Equivalence classes of the screenshot data URL: only the exact PNG prefix followed by
    /// standard, padded base64 decodes; every other shape is dropped rather than failing.
    #[test]
    fn decode_screenshot_data_url_takes_only_a_png_base64_url() {
        let png = b"\x89PNG\r\n\x1a\n";
        let b64 = STANDARD.encode(png);
        assert_eq!(
            decode_screenshot_data_url(&format!("data:image/png;base64,{b64}")),
            Some(png.to_vec())
        );
        for bad in [
            format!("data:image/jpeg;base64,{b64}"),
            format!("DATA:image/png;base64,{b64}"),
            format!("data:image/png,{b64}"),
            format!("data:image/png;base64;{b64}"),
            format!("data:image/png;base64{b64}"),
            format!("data:image/png;base64,,{b64}"),
            format!(" data:image/png;base64,{b64}"),
            format!("data:image/png;base64, {b64}"),
            format!("data:image/png;base64,{b64}\n"),
            format!("data:image/png;base64,{}", b64.trim_end_matches('=')),
            "data:image/png;base64,!!!!".to_string(),
            // URL-safe alphabet: 0xFB 0xFF encodes to "-_8=" there, "+/8=" in standard.
            "data:image/png;base64,-_8=".to_string(),
            b64.clone(),
            String::new(),
        ] {
            assert_eq!(decode_screenshot_data_url(&bad), None, "{bad:?}");
        }
        assert_eq!(
            decode_screenshot_data_url("data:image/png;base64,+/8="),
            Some(vec![0xFB, 0xFF])
        );
    }

    proptest::proptest! {
        /// Round trip: any non-empty byte string survives encode -> data URL -> decode.
        #[test]
        fn decode_screenshot_data_url_round_trips_any_bytes(
            bytes in proptest::collection::vec(proptest::num::u8::ANY, 1..512),
        ) {
            let url = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
            proptest::prop_assert_eq!(decode_screenshot_data_url(&url), Some(bytes));
        }
    }

    /// No stream A means an empty fingerprint. With one open it is 16 hex digits, the same on
    /// every call, and it changes with the file's path and with its length; stream B alone does
    /// not count.
    #[test]
    fn stream_fingerprint_follows_stream_a_path_and_length() {
        let core = Core::new();
        assert_eq!(stream_fingerprint(&core), "");
        crate::test_support::open_fixture_bytes(&core, "B", b"0123456789");
        assert_eq!(
            stream_fingerprint(&core),
            "",
            "stream B is not fingerprinted"
        );

        let open = |bytes: &[u8]| {
            let core = Core::new();
            crate::test_support::open_fixture_bytes(&core, "A", bytes);
            let first = stream_fingerprint(&core);
            assert_eq!(first, stream_fingerprint(&core), "not reproducible");
            assert_eq!(first.len(), 16, "{first}");
            assert!(first
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
            (core, first)
        };
        let (core_a, ten) = open(b"0123456789");
        let (_, other_path) = open(b"0123456789");
        let (_, eleven) = open(b"0123456789A");
        assert_ne!(ten, other_path, "a different path must change it");
        assert_ne!(ten, eleven);

        // Metamorphic: the same path with a different length gives a different fingerprint.
        let path = core_a
            .get_stream(StreamId::A)
            .read()
            .file_path
            .clone()
            .unwrap();
        let by_hand = |len: u64| {
            let mut h = DefaultHasher::new();
            path.hash(&mut h);
            len.hash(&mut h);
            format!("{:016x}", h.finish())
        };
        assert_eq!(ten, by_hand(10));
        assert_ne!(ten, by_hand(11));
    }

    fn fingerprint_by_hand(path: &std::path::Path, len: u64) -> u64 {
        let mut h = DefaultHasher::new();
        path.hash(&mut h);
        len.hash(&mut h);
        h.finish()
    }

    /// Boundary: a hash whose top hex digit is 0 still gives 16 digits (zero-padded). Picks a
    /// file name whose fingerprint has that property, then opens it as stream A.
    #[test]
    fn stream_fingerprint_keeps_leading_zeros() {
        let dir = tempfile::tempdir().unwrap();
        let path = (0..10_000)
            .map(|i| dir.path().join(format!("clip_{i}.ivf")))
            .find(|p| fingerprint_by_hand(p, 4) >> 60 == 0)
            .unwrap();
        std::fs::write(&path, b"abcd").unwrap();
        let core = Core::new();
        let response = crate::dispatch(
            &core,
            &Request {
                id: 1,
                method: "open_stream".to_string(),
                params: serde_json::json!({"stream": "A", "path": path}),
            },
        );
        assert!(response.ok, "{response:?}");
        let fingerprint = stream_fingerprint(&core);
        assert!(fingerprint.starts_with('0'), "{fingerprint}");
        assert_eq!(
            fingerprint,
            format!("{:016x}", fingerprint_by_hand(&path, 4))
        );
    }

    /// The bundle is what the request asked for: defaults when fields are left out, the given
    /// values otherwise, the fingerprint of stream A, the seven metadata files in order, and a
    /// `total_bytes` equal to the sizes on disk.
    #[test]
    fn export_writes_the_request_into_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::new();
        crate::test_support::open_fixture_bytes(&core, "A", b"abcdef");
        let fingerprint = stream_fingerprint(&core);

        let cases = [
            (
                serde_json::json!({"output_dir": dir.path().join("defaults")}),
                ("player", "normal", "display"),
                serde_json::json!({"selected_entity": null, "selected_byte_range": null, "order_type": "display"}),
            ),
            (
                serde_json::json!({
                    "output_dir": dir.path().join("given"),
                    "workspace": "compare",
                    "mode": "diff",
                    "order_type": "decode",
                    "selected_entity": {"kind": "frame", "id": "f3", "frame_index": 3, "byte_offset": 128},
                    "selected_byte_range": [0, u64::MAX],
                }),
                ("compare", "diff", "decode"),
                serde_json::json!({
                    "selected_entity": {"kind": "frame", "id": "f3", "frame_index": 3, "byte_offset": 128},
                    "selected_byte_range": [0, u64::MAX],
                    "order_type": "decode",
                }),
            ),
        ];
        for (params, (workspace, mode, order), selection) in cases {
            let response = export(&core, params);
            assert!(response.ok, "{response:?}");
            let result = response.result.unwrap();
            let bundle = std::path::PathBuf::from(result["bundle_path"].as_str().unwrap());
            let files: Vec<String> =
                serde_json::from_value(result["files_created"].clone()).unwrap();
            assert_eq!(files, METADATA_FILES);
            let on_disk: u64 = files
                .iter()
                .map(|f| std::fs::metadata(bundle.join(f)).unwrap().len())
                .sum();
            assert_eq!(result["total_bytes"], on_disk);
            assert_eq!(result["error"], serde_json::Value::Null);

            let manifest = read_json(&bundle.join("bundle_manifest.json"));
            assert_eq!(manifest["workspace"], workspace);
            assert_eq!(manifest["mode"], mode);
            assert_eq!(manifest["order_type"], order);
            assert_eq!(manifest["stream_fingerprint"], fingerprint.as_str());
            assert_eq!(manifest["selection_state"], selection);
            assert_eq!(read_json(&bundle.join("selection_state.json")), selection);
            assert_eq!(
                read_json(&bundle.join("order_type.json")),
                serde_json::json!({"order_type": order})
            );
        }
    }

    /// A malformed screenshot URL is dropped: the export still succeeds, with no screenshots
    /// directory and no screenshot in `files_created`.
    #[test]
    fn export_with_a_malformed_screenshot_still_succeeds_without_one() {
        let dir = tempfile::tempdir().unwrap();
        for (i, url) in [
            "data:image/jpeg;base64,AAAA",
            "data:image/png;base64,***",
            "x",
        ]
        .into_iter()
        .enumerate()
        {
            let out = dir.path().join(i.to_string());
            let response = export(
                &Core::new(),
                serde_json::json!({"output_dir": out, "screenshot_data_url": url}),
            );
            assert!(response.ok, "{url}: {response:?}");
            let result = response.result.unwrap();
            assert_eq!(result["files_created"], serde_json::json!(METADATA_FILES));
            let bundle = std::path::PathBuf::from(result["bundle_path"].as_str().unwrap());
            assert!(!bundle.join("screenshots").exists(), "{url}");
        }
    }

    /// Error injection: an output directory that cannot be created is answered with `INTERNAL`
    /// and the reason, under the request's id, and nothing is written.
    #[test]
    fn export_into_a_path_that_cannot_hold_a_directory_is_an_internal_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a_file");
        std::fs::write(&file, b"x").unwrap();
        for out in [file.clone(), file.join("below_a_file")] {
            let response = export(&Core::new(), serde_json::json!({"output_dir": out}));
            assert!(!response.ok, "{out:?}");
            assert_eq!(response.id, 9);
            assert!(response.result.is_none());
            let error = response.error.unwrap();
            assert_eq!(error.code, WireErrorCode::Internal);
            assert!(
                error
                    .message
                    .starts_with("Failed to create bundle directory: "),
                "{}",
                error.message
            );
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
    }

    /// Error injection on unix: a read-only output directory refuses the bundle directory.
    #[cfg(unix)]
    #[test]
    fn export_into_a_read_only_directory_is_an_internal_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        // Root ignores the mode bits; only check the refusal where it actually applies.
        let writable = std::fs::create_dir(locked.join("probe")).is_ok();
        let response = export(&Core::new(), serde_json::json!({"output_dir": locked}));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        if writable {
            return;
        }
        let error = response.error.unwrap();
        assert_eq!(error.code, WireErrorCode::Internal);
        assert!(
            error
                .message
                .starts_with("Failed to create bundle directory: "),
            "{}",
            error.message
        );
    }

    /// Params of the wrong shape are `INVALID_DATA` before anything is written.
    #[test]
    fn export_params_of_the_wrong_shape_are_invalid_data() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("never");
        for params in [
            serde_json::json!({"output_dir": 3}),
            serde_json::json!({"output_dir": out, "order_type": "Display"}),
            serde_json::json!({"output_dir": out, "order_type": "presentation"}),
            serde_json::json!({"output_dir": out, "selected_byte_range": [1]}),
            serde_json::json!({"output_dir": out, "selected_byte_range": [-1, 2]}),
            serde_json::json!({"output_dir": out, "selected_entity": {"kind": "frame"}}),
            serde_json::json!({"output_dir": out, "screenshot_data_url": 1}),
            serde_json::json!({"output_dir": out, "workspace": null}),
        ] {
            let response = export(&Core::new(), params.clone());
            assert!(!response.ok, "{params}");
            assert_eq!(
                response.error.unwrap().code,
                WireErrorCode::InvalidData,
                "{params}"
            );
        }
        assert!(!out.exists());
    }
}
