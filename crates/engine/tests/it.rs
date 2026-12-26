//! The integration tests, built as one binary instead of one per file: one link, a fraction of
//! the disk. Add a new `tests/*.rs` file here, or as its own `[[test]]` in Cargo.toml when it
//! must run alone; xtask's `every_integration_test_file_is_built` test fails otherwise.

// Shared helpers, compiled once; the test files reach them as `crate::common`.
mod common;

#[path = "results966.rs"]
mod results966;

#[path = "asset_imports147.rs"]
mod asset_imports147;
#[path = "attach_storage1053.rs"]
mod attach_storage1053;
#[path = "audio_generation672.rs"]
mod audio_generation672;
#[path = "audio_length608.rs"]
mod audio_length608;
#[path = "audio_previews875.rs"]
mod audio_previews875;
#[path = "azure45.rs"]
mod azure45;
#[path = "background749.rs"]
mod background749;
#[path = "background_open.rs"]
mod background_open;
#[path = "background_recover367.rs"]
mod background_recover367;
#[path = "background_save.rs"]
mod background_save;
#[path = "batch_keys517.rs"]
mod batch_keys517;
#[path = "bedrock46.rs"]
mod bedrock46;
#[path = "bfl33.rs"]
mod bfl33;
#[path = "bfl_kontext1060.rs"]
mod bfl_kontext1060;
#[path = "billing_host298.rs"]
mod billing_host298;
#[path = "browser_plugins866.rs"]
mod browser_plugins866;
#[path = "bulk_edits.rs"]
mod bulk_edits;
#[path = "comfy_examples.rs"]
mod comfy_examples;
#[path = "comfy_models970.rs"]
mod comfy_models970;
#[path = "comfy_servers864.rs"]
mod comfy_servers864;
#[path = "comfy_workflow9.rs"]
mod comfy_workflow9;
#[path = "commands.rs"]
mod commands;
#[path = "comments.rs"]
mod comments;
#[path = "compaction.rs"]
mod compaction;
#[path = "context_window1074.rs"]
mod context_window1074;
#[path = "custom_endpoints960.rs"]
mod custom_endpoints960;
#[path = "litellm_images1270.rs"]
mod litellm_images1270;
#[path = "litellm_named1282.rs"]
mod litellm_named1282;
// The disk-usage sampler of the space calibrations (#367); its users reach it as `crate::disk_samples1172`.
#[path = "disk_samples1172.rs"]
mod disk_samples1172;
#[path = "document_input591.rs"]
mod document_input591;
#[path = "fal.rs"]
mod fal;
#[path = "fal_wan607.rs"]
mod fal_wan607;
#[path = "fields.rs"]
mod fields;
#[path = "files.rs"]
mod files;
#[path = "gemini_images.rs"]
mod gemini_images;
#[path = "gemini_images_contract.rs"]
mod gemini_images_contract;
#[path = "generation465_registration.rs"]
mod generation465_registration;
#[path = "generation_foundation465.rs"]
mod generation_foundation465;
#[path = "generations.rs"]
mod generations;
#[path = "genjutsu179.rs"]
mod genjutsu179;
#[path = "held_fanout611.rs"]
mod held_fanout611;
#[path = "held_restart614.rs"]
mod held_restart614;
#[path = "held_results369.rs"]
mod held_results369;
#[path = "ideogram34.rs"]
mod ideogram34;

#[path = "continue1248.rs"]
mod continue1248;
#[path = "image_modes500.rs"]
mod image_modes500;
#[path = "impact114.rs"]
mod impact114;
#[path = "import_ownership334.rs"]
mod import_ownership334;
#[path = "known_media795.rs"]
mod known_media795;
#[path = "layers101.rs"]
mod layers101;
#[path = "layout.rs"]
mod layout;
#[path = "lazy_assets147.rs"]
mod lazy_assets147;
#[path = "ltx30.rs"]
mod ltx30;
#[path = "mask_edit102.rs"]
mod mask_edit102;
#[path = "media_fanout519.rs"]
mod media_fanout519;
#[path = "media_inputs502.rs"]
mod media_inputs502;
#[path = "mesh_generation22.rs"]
mod mesh_generation22;
#[path = "model_swap157.rs"]
mod model_swap157;
#[path = "native_files.rs"]
mod native_files;
#[path = "nested_batch92.rs"]
mod nested_batch92;
#[path = "new_project1226.rs"]
mod new_project1226;
#[path = "node_edits.rs"]
mod node_edits;
#[path = "openai_images.rs"]
mod openai_images;
#[path = "option_fetch529.rs"]
mod option_fetch529;
#[path = "option_lists_plan162.rs"]
mod option_lists_plan162;
#[path = "option_sources162.rs"]
mod option_sources162;
#[path = "ownership_host362.rs"]
mod ownership_host362;
#[path = "paid_image_edit421.rs"]
mod paid_image_edit421;
#[path = "perf152.rs"]
mod perf152;
#[path = "perf_clock370.rs"]
mod perf_clock370;
#[path = "persistence_faults367.rs"]
mod persistence_faults367;
#[path = "project_identity879.rs"]
mod project_identity879;
#[path = "prompt_assist582.rs"]
mod prompt_assist582;
#[path = "provider_mock.rs"]
mod provider_mock;
#[path = "provider_quotes663.rs"]
mod provider_quotes663;
#[path = "pump_during_save367.rs"]
mod pump_during_save367;
#[path = "recovery_copies.rs"]
mod recovery_copies;
#[path = "replicate.rs"]
mod replicate;
#[path = "request_size307.rs"]
mod request_size307;
#[path = "resolve_host332.rs"]
mod resolve_host332;
#[path = "review_contracts.rs"]
mod review_contracts;
#[path = "run_host409.rs"]
mod run_host409;
#[path = "run_resume508.rs"]
mod run_resume508;
#[path = "seedream.rs"]
mod seedream;
#[path = "settled_read_only556.rs"]
mod settled_read_only556;
#[path = "shader_write90.rs"]
mod shader_write90;
#[path = "share.rs"]
mod share;
#[path = "sheet_offline163.rs"]
mod sheet_offline163;
#[path = "sheet_runs163.rs"]
mod sheet_runs163;
#[path = "soul_handles180.rs"]
mod soul_handles180;
#[path = "soul_training680.rs"]
mod soul_training680;
#[path = "space_preflight367.rs"]
mod space_preflight367;
#[path = "space_wiring367.rs"]
mod space_wiring367;
#[path = "split_ownership342.rs"]
mod split_ownership342;
#[path = "stability36.rs"]
mod stability36;
#[path = "staged_replay664.rs"]
mod staged_replay664;
#[path = "staleness_budget.rs"]
mod staleness_budget;
#[path = "tags.rs"]
mod tags;
#[path = "technique94.rs"]
mod technique94;
#[path = "technique_held615.rs"]
mod technique_held615;
#[path = "text_generation84.rs"]
mod text_generation84;
#[path = "timeline109.rs"]
mod timeline109;
#[path = "timeline574.rs"]
mod timeline574;
#[path = "token_rates595.rs"]
mod token_rates595;
#[path = "topaz37.rs"]
mod topaz37;
#[path = "trained_styles167.rs"]
mod trained_styles167;
#[path = "video_generation559.rs"]
mod video_generation559;
#[path = "video_to_text84.rs"]
mod video_to_text84;

#[path = "deepgram40.rs"]
mod deepgram40;
#[path = "huggingface48.rs"]
mod huggingface48;

#[path = "gemini44.rs"]
mod gemini44;

#[path = "openai_audio39.rs"]
mod openai_audio39;

#[path = "grok31.rs"]
mod grok31;

#[path = "hunyuan42.rs"]
mod hunyuan42;

#[path = "alibaba32.rs"]
mod alibaba32;

#[path = "recraft35.rs"]
mod recraft35;
#[path = "rodin41.rs"]
mod rodin41;

#[path = "templates952/author.rs"]
mod templates952_author;

#[path = "template_updates954.rs"]
mod template_updates954;
#[path = "templates952.rs"]
mod templates952;
#[path = "tripo_v3_1221.rs"]
mod tripo_v3_1221;

#[path = "magnific38.rs"]
mod magnific38;

#[path = "stopped_cards.rs"]
mod stopped_cards;
#[path = "svg_template35.rs"]
mod svg_template35;

#[path = "minimax27.rs"]
mod minimax27;
#[path = "pika29.rs"]
mod pika29;

#[path = "heygen43.rs"]
mod heygen43;

#[path = "stl569.rs"]
mod stl569;

#[path = "model_retirement.rs"]
mod model_retirement;
#[path = "named_versions.rs"]
mod named_versions;

#[path = "price_ahead.rs"]
mod price_ahead;

#[path = "last_run1284.rs"]
mod last_run1284;
