//! **图像生成 / 图像编辑**：把 stable-diffusion.cpp 的 `sd-cli` 当成外部进程来跑。
//!
//! 面向桌面壳与无头 daemon 的**同一份**实现：桌面壳的 `#[tauri::command]` 薄壳在
//! `src-tauri/src/image_gen.rs` 里转发过来，`aicutd` 由 `rpc` 分发到这里。
//!
//! 和视频生成共用同一套 sd.cpp 引擎（`sdcpp`）与「拼参数 → 起子进程 → 读 stderr
//! 进度」的流程，但图像这边一条命令同时覆盖三种用法：
//!
//! - **文生图**：不传 `--init-img`；
//! - **图生图 / 局部重绘**：`--init-img` + 可选 `--mask` + `--strength`（白色 = 重绘）；
//! - **指令改图**：FLUX.1 Kontext / Qwen-Image-Edit 用 `--ref-image`；涂抹了 mask 时
//!   再叠一层 `--init-img` + `--mask`，让局部重绘也按参考图条件走。
//!
//! 家族差异全部收在 [`ImageSpec`] 里：单文件 checkpoint 还是分体权重、文本编码器
//! 用 `--llm` 还是 `--clip_l` + `--t5xxl`、要不要视觉投影层（`--llm_vision`）、
//! 默认步数 / CFG / flow shift、宽高对齐单位。
//!
//! 显存策略与视频一致：默认 `--offload-to-cpu` + `--mmap` + `--vae-tiling` +
//! `--max-vram 0`；大模型在 16 GB 机器上主要靠权重放内存。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::host::Host;
use crate::network::NetworkRuntime;
use crate::{image_prep, media, models, sdcpp};

pub const EVENT_IMAGE_GEN: &str = "image-gen-progress";

/// 权重文件在模型目录里怎么找：一个角色 + 若干文件名片段（小写包含匹配）。
#[derive(Debug, Clone, Copy)]
pub struct FileRole {
    /// `model` / `dit` / `vae` / `te` / `te_aux` / `te_vision` / `tokenizer`。
    pub role: &'static str,
    /// 按顺序尝试的文件名片段。
    pub needles: &'static [&'static str],
    /// 缺这个文件还能不能跑。
    pub required: bool,
}

/// 权重布局：SD 1.5 / SDXL 是一个 checkpoint，其余是 DiT + VAE + 文本编码器。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightLayout {
    /// `-m xxx.safetensors`
    Single,
    /// `--diffusion-model` + `--vae` (+ 文本编码器)
    Split,
}

/// 文本编码器接在哪个参数上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoder {
    /// 单文件 checkpoint 自带文本编码器。
    None,
    /// `--llm`：Qwen2.5-VL（Qwen-Image）/ Qwen3（Z-Image）。
    Llm,
    /// `--clip_l` + `--t5xxl`：FLUX 的 CLIP-L + T5-XXL。
    ClipLAndT5,
}

/// 一个图像模型家族的完整生成规格。
#[derive(Debug, Clone, Copy)]
pub struct ImageSpec {
    pub layout: WeightLayout,
    pub encoder: TextEncoder,
    /// Qwen-Image-Edit 2509 需要 `--llm_vision`（Qwen2.5-VL 视觉投影层）。
    pub vision: bool,
    /// 用 `--ref-image` 做整图指令编辑（Kontext / Qwen-Image-Edit）。
    pub ref_edit: bool,
    /// 能不能文生图（SD 1.5 那档是 inpainting 专用权重，只能改图）。
    pub draw: bool,
    /// 官方建议的采样步数。
    pub steps: u32,
    /// 官方建议的 CFG。
    pub cfg: f32,
    /// 官方建议的 flow shift；`None` = 不传，用 sd.cpp 默认值。
    pub flow_shift: Option<f32>,
    /// 采样器；`None` 用 sd.cpp 默认值。
    pub sampler: Option<&'static str>,
    /// 是否支持负向提示词（CFG=1 的蒸馏模型忽略它）。
    pub negative: bool,
    /// 宽高对齐单位（SD 64 / FLUX 16 / Qwen 32）。
    pub multiple: u32,
    /// 权重文件角色。
    pub roles: &'static [FileRole],
}

const SD15_FILES: &[FileRole] = &[FileRole {
    role: "model",
    needles: &["sd-v1-5-inpainting"],
    required: true,
}];

const SDXL_FILES: &[FileRole] = &[FileRole {
    role: "model",
    needles: &["sd_xl_base"],
    required: true,
}];

const ZIMAGE_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["z_image_turbo"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["ae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen3"],
        required: true,
    },
];

const FLUX_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["flux1-schnell"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["ae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["t5xxl"],
        required: true,
    },
    FileRole {
        role: "te_aux",
        needles: &["clip_l"],
        required: true,
    },
];

const KONTEXT_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["flux1-kontext"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["ae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["t5xxl"],
        required: true,
    },
    FileRole {
        role: "te_aux",
        needles: &["clip_l"],
        required: true,
    },
];

const QWEN_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["qwen_image-q4", "qwen-image-q4"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["vae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen2.5-vl"],
        required: true,
    },
];

const QWEN_EDIT_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["qwen-image-edit"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["vae"],
        required: true,
    },
    // 视觉投影层先认领，避免 `qwen2.5-vl` 宽匹配把 mmproj 当成主文本编码器。
    FileRole {
        role: "te_vision",
        needles: &["mmproj"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen2.5-vl"],
        required: true,
    },
];

/// FLUX.2 klein：4B / 9B 两个档共用同一套角色，文本编码器分别是 Qwen3-4B / Qwen3-8B。
const FLUX2_KLEIN_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["flux-2-klein-4b", "flux-2-klein-9b"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["flux2-vae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen3-4b", "qwen3-8b"],
        required: true,
    },
];

/// FLUX.3 Image Klein：FLUX.3 DiT + FLUX.2 VAE + Qwen3-VL 4B（`--llm`）。
const FLUX3_KLEIN_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["flux3-image-klein"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["flux2-vae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen3vl-4b"],
        required: true,
    },
];

/// Qwen-Image 2.1：新版 Qwen-Image VAE + Qwen3-VL 8B；指令改图要视觉投影层。
const QWEN_21_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["qwen_image_2.1"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["qwen_image_2.1_vae"],
        required: true,
    },
    // 视觉投影层先认领，避免 `qwen3vl-8b` 宽匹配把 mmproj 当成主文本编码器。
    FileRole {
        role: "te_vision",
        needles: &["mmproj"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen3vl-8b"],
        required: true,
    },
];

/// MOSS-Image SFT：5B DiT + FLUX.2 VAE + Qwen3.5 9B，另需外置 Qwen3.5 tokenizer。
const MOSS_FILES: &[FileRole] = &[
    FileRole {
        role: "dit",
        needles: &["moss-image-sft"],
        required: true,
    },
    FileRole {
        role: "vae",
        needles: &["flux2-vae"],
        required: true,
    },
    FileRole {
        role: "te",
        needles: &["qwen3.5"],
        required: true,
    },
    FileRole {
        role: "tokenizer",
        needles: &["tokenizer_qwen3.5"],
        required: true,
    },
];

impl ImageSpec {
    /// 这个家族能不能用 `sd-cli` 生成 / 编辑图像。
    pub fn for_family(family: models::ModelFamily) -> Option<Self> {
        match family {
            models::ModelFamily::Sd15 => Some(Self {
                layout: WeightLayout::Single,
                encoder: TextEncoder::None,
                vision: false,
                ref_edit: false,
                draw: false,
                steps: 20,
                cfg: 7.5,
                flow_shift: None,
                sampler: Some("euler_a"),
                negative: true,
                multiple: 64,
                roles: SD15_FILES,
            }),
            models::ModelFamily::Sdxl => Some(Self {
                layout: WeightLayout::Single,
                encoder: TextEncoder::None,
                vision: false,
                ref_edit: false,
                draw: true,
                steps: 25,
                cfg: 7.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: true,
                multiple: 64,
                roles: SDXL_FILES,
            }),
            models::ModelFamily::ZImageTurbo => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                vision: false,
                ref_edit: false,
                draw: true,
                steps: 8,
                cfg: 1.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: false,
                multiple: 32,
                roles: ZIMAGE_FILES,
            }),
            models::ModelFamily::Flux1Schnell => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::ClipLAndT5,
                vision: false,
                ref_edit: false,
                draw: true,
                steps: 4,
                cfg: 1.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: false,
                multiple: 16,
                roles: FLUX_FILES,
            }),
            models::ModelFamily::Flux1Kontext => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::ClipLAndT5,
                vision: false,
                ref_edit: true,
                draw: false,
                steps: 20,
                cfg: 1.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: false,
                multiple: 16,
                roles: KONTEXT_FILES,
            }),
            models::ModelFamily::QwenImage => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                vision: false,
                ref_edit: false,
                draw: true,
                steps: 20,
                cfg: 2.5,
                flow_shift: Some(3.0),
                sampler: Some("euler"),
                negative: true,
                multiple: 32,
                roles: QWEN_FILES,
            }),
            models::ModelFamily::QwenImageEdit => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                vision: true,
                ref_edit: true,
                draw: false,
                steps: 20,
                cfg: 2.5,
                flow_shift: Some(3.0),
                sampler: Some("euler"),
                negative: false,
                multiple: 32,
                roles: QWEN_EDIT_FILES,
            }),
            models::ModelFamily::Flux2Klein => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                vision: false,
                ref_edit: true,
                draw: true,
                steps: 4,
                cfg: 1.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: false,
                multiple: 16,
                roles: FLUX2_KLEIN_FILES,
            }),
            models::ModelFamily::Flux3Klein => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                vision: false,
                ref_edit: true,
                draw: true,
                steps: 16,
                cfg: 1.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: false,
                multiple: 16,
                roles: FLUX3_KLEIN_FILES,
            }),
            models::ModelFamily::QwenImage21 => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                // 指令改图走 `--llm_vision`（Qwen3-VL mmproj）。
                vision: true,
                ref_edit: true,
                draw: true,
                steps: 20,
                // 2.1 的 flow schedule 随分辨率自动选，不再传 `--flow-shift`。
                cfg: 6.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: true,
                multiple: 32,
                roles: QWEN_21_FILES,
            }),
            models::ModelFamily::MossImage => Some(Self {
                layout: WeightLayout::Split,
                encoder: TextEncoder::Llm,
                // 指令改图要额外 LoRA，本管线不接；只开文生图。
                vision: false,
                ref_edit: false,
                draw: true,
                steps: 20,
                cfg: 3.0,
                flow_shift: None,
                sampler: Some("euler"),
                negative: true,
                multiple: 16,
                roles: MOSS_FILES,
            }),
            _ => None,
        }
    }

    /// 宽高对齐到模型要求的倍数（不小于 64）。
    pub fn align(&self, value: u32) -> u32 {
        value.max(64).div_ceil(self.multiple) * self.multiple
    }

    /// 在模型目录里按角色找权重文件。
    pub fn resolve(&self, dir: &Path) -> Result<ModelFiles, String> {
        let mut found: Vec<(&'static str, PathBuf)> = Vec::new();
        let mut used: Vec<PathBuf> = Vec::new();
        for role in self.roles {
            let hit = role
                .needles
                .iter()
                .find_map(|needle| find_model_file(dir, needle, &used));
            match hit {
                Some(path) => {
                    used.push(path.clone());
                    found.push((role.role, path));
                }
                None if role.required => {
                    return Err(format!(
                        "{} 缺少 {} 权重（{}）",
                        dir.display(),
                        role.role,
                        role.needles.join(" / ")
                    ));
                }
                None => {}
            }
        }
        let take = |name: &str| {
            found
                .iter()
                .find(|(role, _)| *role == name)
                .map(|(_, path)| path.clone())
        };
        Ok(ModelFiles {
            model: take("model"),
            dit: take("dit"),
            vae: take("vae"),
            te: take("te"),
            te_aux: take("te_aux"),
            te_vision: take("te_vision"),
            tokenizer: take("tokenizer"),
        })
    }
}

/// 一次生成用到的权重文件（角色 → 路径）。
#[derive(Debug, Clone, Default)]
pub struct ModelFiles {
    /// SD 1.5 / SDXL 的单文件 checkpoint。
    pub model: Option<PathBuf>,
    pub dit: Option<PathBuf>,
    pub vae: Option<PathBuf>,
    pub te: Option<PathBuf>,
    /// FLUX 的 CLIP-L。
    pub te_aux: Option<PathBuf>,
    /// Qwen-Image-Edit / Qwen-Image 2.1 的视觉投影层。
    pub te_vision: Option<PathBuf>,
    /// MOSS-Image 的外置 tokenizer.json（`--tokenizer`）。
    pub tokenizer: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenRequest {
    pub model_id: String,
    pub prompt: String,
    pub negative_prompt: Option<String>,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub seed: i64,
    pub cfg_scale: f32,
    pub flow_shift: Option<f32>,
    /// 原图绝对路径：图生图 / 局部重绘 / 指令改图。
    pub init_image: Option<String>,
    /// 白色涂抹区域 + 透明背景的 PNG data URL。
    pub mask_png: Option<String>,
    /// 重绘强度（0..1）；只有带原图时生效。
    pub strength: Option<f32>,
    /// 默认 true：权重放内存、按需进显存。
    pub offload_to_cpu: Option<bool>,
    /// 默认 true：VAE 分块，降低解码峰值。
    pub vae_tiling: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenProgress {
    /// `preparing` / `running` / `done` / `error` / `cancelled`
    pub state: String,
    pub message: Option<String>,
    /// 0..1；没有可解析的 step 时是 0。
    pub progress: f32,
    pub elapsed: f64,
    pub step: Option<u32>,
    pub total_steps: Option<u32>,
    /// 扩散过程中的中间态预览图（缓存目录里的 PNG 绝对路径）。
    pub preview: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageGenResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

struct Runtime {
    running: AtomicBool,
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime {
        running: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        child: Mutex::new(None),
    })
}

fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn emit(
    host: &dyn Host,
    state: &str,
    message: Option<String>,
    progress: f32,
    elapsed: f64,
    step: Option<u32>,
    total_steps: Option<u32>,
) {
    let payload = ImageGenProgress {
        state: state.to_string(),
        message,
        progress: progress.clamp(0.0, 1.0),
        elapsed,
        step,
        total_steps,
        preview: None,
    };
    match serde_json::to_value(payload) {
        Ok(value) => host.emit(EVENT_IMAGE_GEN, value),
        Err(error) => eprintln!("[image-gen] 进度事件序列化失败：{error}"),
    }
}

/// 带中间态预览的进度事件：预览图是缓存目录里的 PNG，前端用 `fileUrl` 渲染。
fn emit_preview(
    host: &dyn Host,
    message: String,
    progress: f32,
    elapsed: f64,
    step: Option<u32>,
    total_steps: Option<u32>,
    preview: &Path,
) {
    let payload = ImageGenProgress {
        state: "running".into(),
        message: Some(message),
        progress: progress.clamp(0.0, 1.0),
        elapsed,
        step,
        total_steps,
        preview: Some(preview.to_string_lossy().into_owned()),
    };
    match serde_json::to_value(payload) {
        Ok(value) => host.emit(EVENT_IMAGE_GEN, value),
        Err(error) => eprintln!("[image-gen] 预览事件序列化失败：{error}"),
    }
}

fn begin_task() -> Result<(), String> {
    if runtime().running.swap(true, Ordering::SeqCst) {
        return Err("已有图像生成任务正在运行".into());
    }
    runtime().cancelled.store(false, Ordering::Relaxed);
    if let Ok(mut slot) = runtime().child.lock() {
        *slot = None;
    }
    Ok(())
}

fn end_task() {
    if let Ok(mut slot) = runtime().child.lock() {
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    runtime().running.store(false, Ordering::SeqCst);
}

fn find_model_file(dir: &Path, needle: &str, used: &[PathBuf]) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            path.is_file()
                && !used.contains(path)
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map(|name| name.to_lowercase().contains(needle))
                    .unwrap_or(false)
        })
}

fn parse_step(line: &str, expected: u32) -> Option<(u32, u32)> {
    // 「saved 2/20 images」这种收尾统计不是采样步，别让进度打回去。
    if line.contains("saved") || line.contains("images") {
        return None;
    }
    for token in line.split_whitespace() {
        let Some((left, right)) = token.split_once('/') else {
            continue;
        };
        let Ok(step) = left
            .trim_matches(|c: char| !c.is_ascii_digit())
            .parse::<u32>()
        else {
            continue;
        };
        let Ok(total) = right
            .trim_matches(|c: char| !c.is_ascii_digit())
            .parse::<u32>()
        else {
            continue;
        };
        if total == expected && total > 0 && step <= total {
            return Some((step, total));
        }
    }
    None
}

fn pump<R: std::io::Read + Send + 'static>(stream: Option<R>, tx: mpsc::Sender<String>) {
    let Some(stream) = stream else {
        return;
    };
    std::thread::spawn(move || {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
}

fn tail_text(lines: &VecDeque<String>) -> String {
    let start = lines.len().saturating_sub(8);
    lines
        .iter()
        .skip(start)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n")
}

/// 拼 `sd-cli` 参数。单独抽出来，测试可以逐条核对每个家族的差异。
#[allow(clippy::too_many_arguments)]
fn command_args(
    spec: ImageSpec,
    files: &ModelFiles,
    output: &Path,
    prompt: &str,
    negative: Option<&str>,
    width: u32,
    height: u32,
    steps: u32,
    seed: i64,
    cfg_scale: f32,
    flow_shift: Option<f32>,
    strength: f32,
    init: Option<&Path>,
    mask: Option<&Path>,
    offload_to_cpu: bool,
    vae_tiling: bool,
) -> Vec<String> {
    macro_rules! arg {
        ($args:expr; $($value:expr),+ $(,)?) => {
            $( $args.push($value.to_string()); )+
        };
    }

    let mut args: Vec<String> = Vec::new();
    arg!(args; "-M", "img_gen");

    match spec.layout {
        WeightLayout::Single => {
            if let Some(model) = &files.model {
                arg!(args; "-m", model.to_string_lossy());
            }
        }
        WeightLayout::Split => {
            if let Some(dit) = &files.dit {
                arg!(args; "--diffusion-model", dit.to_string_lossy());
            }
            if let Some(vae) = &files.vae {
                arg!(args; "--vae", vae.to_string_lossy());
            }
        }
    }
    match spec.encoder {
        TextEncoder::None => {}
        TextEncoder::Llm => {
            if let Some(te) = &files.te {
                arg!(args; "--llm", te.to_string_lossy());
            }
        }
        TextEncoder::ClipLAndT5 => {
            if let Some(aux) = &files.te_aux {
                arg!(args; "--clip_l", aux.to_string_lossy());
            }
            if let Some(te) = &files.te {
                arg!(args; "--t5xxl", te.to_string_lossy());
            }
        }
    }
    if spec.vision {
        if let Some(vision) = &files.te_vision {
            arg!(args; "--llm_vision", vision.to_string_lossy());
        }
    }
    // MOSS-Image 的 Qwen3.5 词表和内嵌 Qwen tokenizer 不同，必须外置。
    if let Some(tokenizer) = &files.tokenizer {
        arg!(args; "--tokenizer", tokenizer.to_string_lossy());
    }
    if spec.negative {
        if let Some(negative) = negative.map(str::trim).filter(|text| !text.is_empty()) {
            arg!(args; "-n", negative);
        }
    }
    if let Some(sampler) = spec.sampler {
        arg!(args; "--sampling-method", sampler);
    }
    arg!(args; "-p", prompt);
    arg!(args; "--cfg-scale", format!("{cfg_scale:.2}"));
    arg!(args; "-W", width);
    arg!(args; "-H", height);
    arg!(args; "--steps", steps);
    arg!(args; "-s", seed);
    if let Some(shift) = flow_shift {
        arg!(args; "--flow-shift", format!("{shift:.2}"));
    }

    // 指令改图：原图作为参考条件（整图编辑，不需要 mask）。
    if let Some(init) = init {
        if spec.ref_edit {
            arg!(args; "-r", init.to_string_lossy());
        }
    }
    // 图生图 / 局部重绘：带 mask 时按强度只重绘白色区域；没涂 mask 时是整图重绘。
    // 指令改图家族只有在涂了 mask 时才额外走 init，避免把整图编辑降级成普通 img2img。
    let use_init = match init {
        Some(_) if spec.ref_edit => mask.is_some(),
        Some(_) => true,
        None => false,
    };
    if use_init {
        let init = init.expect("use_init 只在有原图时为真");
        arg!(args; "--init-img", init.to_string_lossy());
        if let Some(mask) = mask {
            arg!(args; "--mask", mask.to_string_lossy());
        }
        arg!(args; "--strength", format!("{strength:.2}"));
    }

    arg!(args; "--rng", "cpu");
    arg!(args; "--max-vram", 0);
    arg!(args; "-o", output.to_string_lossy());
    if offload_to_cpu {
        arg!(args; "--offload-to-cpu", "--mmap");
    }
    if vae_tiling {
        arg!(args; "--vae-tiling");
    }
    args
}

/// Metal 上的已知 sd.cpp 缺陷规避（都在 [sd.cpp #2149] / [#1990] 里复现过）：
///
/// - `#2149`：Metal 的 `GROUP_NORM` 只写 batch 0，开启 batched CFG 后第二个分支
///   保持未初始化，SD 1.5 / SDXL 会稳定产出全白图。关掉这一条即可绕开；
///   CPU / CUDA / Vulkan 不受影响，保持默认（更快）。
/// - `#1990`：Apple M5 的 Metal tensor API 会让 Z-Image Turbo 静默输出全白 PNG
///   （退出码仍是 0）。Z-Image 在 Metal 上改用非 tensor 路径。
///
/// 注意：上游 PR #2296 已修 GROUP_NORM 的 batch 处理。等 `sdcpp` 的 `REVISION`
/// 换成包含该修复的 release 后，`--batched-cfg off` 就可以删掉。
///
/// [#2149]: https://github.com/leejet/stable-diffusion.cpp/issues/2149
/// [#1990]: https://github.com/leejet/stable-diffusion.cpp/issues/1990
fn metal_guard_args(device: &str) -> &'static [&'static str] {
    if device == "metal" {
        &["--batched-cfg", "off"]
    } else {
        &[]
    }
}

/// Z-Image 在 Metal 上要关掉 tensor API（见 [`metal_guard_args`] 的 #1990）。
fn metal_env(device: &str, family: models::ModelFamily) -> Option<(&'static str, &'static str)> {
    (device == "metal" && family == models::ModelFamily::ZImageTurbo)
        .then_some(("GGML_METAL_TENSOR_DISABLE", "1"))
}

/// 中间态预览目录的 RAII 清理：进程退出 / 出错 / 取消都会删掉临时 PNG。
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 预览密度：整条采样大约 4 张（VAE 解码不便宜，别每步都解一次）。
fn preview_interval(steps: u32) -> u32 {
    (steps / 4).max(1)
}

/// `--preview` 参数：用模型自己的 VAE 解码中间潜空间。
///
/// `tae` 需要额外下载 TAESD 权重，`proj` 只做低成本投影（太糊），所以默认 `vae`。
fn preview_args(steps: u32, pattern: &Path) -> Vec<String> {
    vec![
        "--preview".into(),
        "vae".into(),
        "--preview-interval".into(),
        preview_interval(steps).to_string(),
        "--preview-path".into(),
        pattern.to_string_lossy().into_owned(),
    ]
}

/// 文件名里的序号：`preview-003.png` → 3。
fn preview_step(path: &Path) -> Option<u32> {
    let stem = path.file_stem()?.to_str()?;
    stem.rsplit_once('-')?.1.parse().ok()
}

/// 目录里序号最大的一张预览。
fn latest_preview(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("png"))
        .max_by_key(|path| preview_step(path))
}

/// 后台盯着预览目录：新 PNG 写完就推一条带 `preview` 的进度事件。
///
/// sd.cpp 的预览从「第一个 interval」开始编号（`preview-000` = 第 interval 步），
/// 所以实际步数按 `(序号 + 1) × interval` 估算。
fn spawn_preview_watcher(
    host: Arc<dyn Host>,
    dir: PathBuf,
    steps: u32,
    interval: u32,
    stop: Arc<AtomicBool>,
    started: Instant,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut last: Option<PathBuf> = None;
        // (路径, 上一轮看到的大小)：大小稳定后才发，避免推到半张图。
        let mut pending: Option<(PathBuf, u64)> = None;
        while !stop.load(Ordering::Relaxed) {
            match latest_preview(&dir) {
                Some(path) if last.as_ref() != Some(&path) => {
                    let size = std::fs::metadata(&path)
                        .map(|meta| meta.len())
                        .unwrap_or(0);
                    if size == 0 {
                        pending = None;
                    } else if let Some((waiting, waiting_size)) = &pending {
                        if waiting == &path && *waiting_size == size {
                            let index = preview_step(&path).unwrap_or(0);
                            let done = ((index + 1) * interval).clamp(1, steps.max(1));
                            emit_preview(
                                host.as_ref(),
                                format!("预览 {done} / {steps}"),
                                0.05 + 0.9 * (done as f32 / steps.max(1) as f32),
                                started.elapsed().as_secs_f64(),
                                Some(done),
                                Some(steps),
                                &path,
                            );
                            last = Some(path);
                            pending = None;
                        } else {
                            pending = Some((path, size));
                        }
                    } else {
                        pending = Some((path, size));
                    }
                }
                _ => pending = None,
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn run(
    host: &Arc<dyn Host>,
    device: &str,
    cli: &Path,
    family: models::ModelFamily,
    spec: ImageSpec,
    files: &ModelFiles,
    output: &Path,
    prompt: &str,
    negative: Option<&str>,
    width: u32,
    height: u32,
    steps: u32,
    seed: i64,
    cfg_scale: f32,
    flow_shift: Option<f32>,
    strength: f32,
    init: Option<&Path>,
    mask: Option<&Path>,
    offload_to_cpu: bool,
    vae_tiling: bool,
) -> Result<(), String> {
    let mut args = command_args(
        spec,
        files,
        output,
        prompt,
        negative,
        width,
        height,
        steps,
        seed,
        cfg_scale,
        flow_shift,
        strength,
        init,
        mask,
        offload_to_cpu,
        vae_tiling,
    );
    // Metal 的 batched CFG 会产出全白图（sd.cpp #2149）。
    args.extend(metal_guard_args(device).iter().map(|arg| arg.to_string()));
    // macOS 的 CPU 是「Metal 包 + 强制 CPU」：不传这一条，包里默认走 Metal。
    if let Some(backend) = sdcpp::backend_arg(device) {
        args.push("--backend".to_string());
        args.push(backend.to_string());
    }
    // 扩散中间态：sd.cpp 每 N 步把当前潜空间解码成 PNG，前端实时预览。
    let preview_dir = media::cache_dir(host.as_ref())
        .map_err(|error| format!("准备预览目录失败：{error}"))?
        .join(format!(
            "image-gen-preview-{}-{}",
            std::process::id(),
            stamp()
        ));
    std::fs::create_dir_all(&preview_dir).map_err(|error| format!("准备预览目录失败：{error}"))?;
    let _preview_guard = TempDir(preview_dir.clone());
    let preview_pattern = preview_dir.join("preview-%03d.png");
    // 图生图 / 局部重绘只跑 strength 比例的步数：预览密度按实际步数算，
    // 否则 8 步 × 0.6 只跑 5 步，却按 8 步排预览会少给好几张。
    let preview_steps = if init.is_some() {
        ((steps as f32 * strength).round() as u32).max(1)
    } else {
        steps
    };
    args.extend(preview_args(preview_steps, &preview_pattern));
    let started = Instant::now();
    let mut command = Command::new(cli);
    command
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some((key, value)) = metal_env(device, family) {
        command.env(key, value);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }

    eprintln!(
        "[image-gen] 启动 {}（{}×{}，{} 步，{}）",
        cli.display(),
        width,
        height,
        steps,
        output.display()
    );
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动 sd-cli 失败：{error}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    if let Ok(mut slot) = runtime().child.lock() {
        *slot = Some(child);
    }

    let (tx, rx) = mpsc::channel::<String>();
    pump(stdout, tx.clone());
    pump(stderr, tx.clone());
    drop(tx);

    // 预览文件由 samplers 边跑边写：独立线程盯着目录，写完一张推一条事件。
    let preview_stop = Arc::new(AtomicBool::new(false));
    let preview_handle = spawn_preview_watcher(
        Arc::clone(host),
        preview_dir.clone(),
        preview_steps,
        preview_interval(preview_steps),
        Arc::clone(&preview_stop),
        started,
    );

    let mut tail: VecDeque<String> = VecDeque::new();
    let mut last_emit = Instant::now() - Duration::from_secs(1);
    let mut current_step = 0u32;
    let mut total_steps = steps;

    for line in rx {
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        if let Some((step, total)) = parse_step(&line, steps) {
            current_step = step;
            total_steps = total;
        }
        if tail.len() >= 60 {
            tail.pop_front();
        }
        tail.push_back(line.clone());
        if last_emit.elapsed() >= Duration::from_millis(200) {
            let progress = if total_steps > 0 && current_step > 0 {
                (current_step as f32 / total_steps as f32) * 0.95
            } else {
                0.0
            };
            emit(
                host.as_ref(),
                "running",
                Some(line.clone()),
                progress,
                started.elapsed().as_secs_f64(),
                (current_step > 0).then_some(current_step),
                (total_steps > 0).then_some(total_steps),
            );
            last_emit = Instant::now();
        }
    }

    let child = runtime().child.lock().ok().and_then(|mut slot| slot.take());
    let status = match child {
        Some(mut child) => child.wait().ok(),
        None => None,
    };
    // 采样结束：先停预览线程，再让临时目录随 guard 一起清掉。
    preview_stop.store(true, Ordering::Relaxed);
    let _ = preview_handle.join();
    if runtime().cancelled.load(Ordering::Relaxed) {
        return Err("已取消".into());
    }
    match status {
        Some(status) if status.success() => {
            let size = std::fs::metadata(output)
                .map(|meta| meta.len())
                .unwrap_or(0);
            if size == 0 {
                return Err(format!("sd-cli 没有产出图片：{}", tail_text(&tail)));
            }
            emit(
                host.as_ref(),
                "running",
                Some("解码完成".into()),
                0.99,
                started.elapsed().as_secs_f64(),
                Some(total_steps),
                Some(total_steps),
            );
            Ok(())
        }
        Some(status) => Err(format!(
            "sd-cli 退出码 {}：{}",
            status
                .code()
                .map(|code| code.to_string())
                .unwrap_or_default(),
            tail_text(&tail)
        )),
        None => Err("sd-cli 没有正常结束".into()),
    }
}

/// 把素材库里的任意图片转成 PNG：ffmpeg 顺带处理 EXIF 旋转 / WebP / HEIC。
///
/// 实现就在 `image_prep`（云端出图与本地 sd.cpp 共用同一份缩放规则）。
pub async fn prepare_init_image(host: &dyn Host, source: &str) -> Result<PathBuf, String> {
    image_prep::prepare_init_image(host, source).await
}

/// 把前端画布导出的 `data:image/png;base64,...` 落到缓存目录。
fn write_mask(host: &dyn Host, png: &str) -> Result<PathBuf, String> {
    const PREFIX: &str = "data:image/png;base64,";
    const LIMIT: usize = 32 * 1024 * 1024;
    let payload = png.trim().strip_prefix(PREFIX).unwrap_or(png.trim());
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|error| format!("mask 数据无效：{error}"))?;
    if bytes.is_empty() {
        return Err("mask 数据为空".into());
    }
    if bytes.len() > LIMIT {
        return Err("mask 图片过大".into());
    }
    let path = media::cache_dir(host)?.join(format!(
        "image-gen-mask-{}-{}.png",
        std::process::id(),
        stamp()
    ));
    std::fs::write(&path, bytes).map_err(|error| format!("写入 mask 失败：{error}"))?;
    Ok(path)
}

fn cleanup(paths: &[Option<PathBuf>]) {
    for path in paths.iter().flatten() {
        let _ = std::fs::remove_file(path);
    }
}

pub async fn image_gen_start(
    host: &Arc<dyn Host>,
    network: &NetworkRuntime,
    request: ImageGenRequest,
) -> Result<ImageGenResult, String> {
    if request.prompt.trim().is_empty() {
        return Err("提示词不能为空".into());
    }
    if crate::video_gen::is_running() {
        return Err("已有视频生成任务正在运行，请先停止它".into());
    }
    let entry = models::by_id(&request.model_id)
        .ok_or_else(|| format!("未知模型：{}", request.model_id))?;
    if entry.feature != "image-gen" {
        return Err(format!("{} 不是图像生成模型", entry.name));
    }
    let model_dir = models::require_dir(host.as_ref(), entry)?;
    let spec = ImageSpec::for_family(entry.family)
        .ok_or_else(|| format!("{} 不支持 sd.cpp 图像生成", entry.name))?;
    let files = spec.resolve(&model_dir)?;

    let pack = sdcpp::effective_pack(host.as_ref(), network)
        .ok_or_else(|| "没有可用的 sd.cpp 引擎".to_string())?;
    let cli = sdcpp::cli_path(host.as_ref(), pack).ok_or_else(|| {
        format!(
            "sd.cpp 引擎还没下载（{}）",
            sdcpp::effective_device(host.as_ref(), network)
        )
    })?;
    let device = sdcpp::effective_device(host.as_ref(), network);

    let width = spec.align(request.width.clamp(256, 2048));
    let height = spec.align(request.height.clamp(256, 2048));
    // 0 表示「用模型家族的官方默认值」；界面正常会带上具体数字。
    let steps = if request.steps == 0 {
        spec.steps
    } else {
        request.steps.clamp(1, 60)
    };
    let cfg_scale = if request.cfg_scale <= 0.0 {
        spec.cfg
    } else {
        request.cfg_scale.clamp(0.0, 20.0)
    };
    let strength = request.strength.unwrap_or(0.75).clamp(0.05, 1.0);
    let flow_shift = request.flow_shift.or(spec.flow_shift);
    let offload = request.offload_to_cpu.unwrap_or(true);
    let vae_tiling = request.vae_tiling.unwrap_or(true);

    if request.init_image.is_none() && request.mask_png.is_some() {
        return Err("涂抹 mask 前先选择一张图片".into());
    }
    // 只改图的模型（SD 1.5 重绘 / Kontext / Qwen-Image-Edit）没有文生图能力：
    // 界面上它们只在图像编辑页出现，这里再兜一层，防止旧快捷键 / 外部调用绕过界面。
    if !spec.draw && request.init_image.is_none() {
        return Err(format!("{} 只能用于图像编辑，请先选择一张原图", entry.name));
    }
    let init = match request.init_image.as_deref() {
        Some(source) => Some(prepare_init_image(host.as_ref(), source).await?),
        None => None,
    };
    let mask = match request.mask_png.as_deref() {
        Some(png) => match write_mask(host.as_ref(), png) {
            Ok(path) => Some(path),
            Err(error) => {
                if let Some(init) = &init {
                    let _ = std::fs::remove_file(init);
                }
                return Err(error);
            }
        },
        None => None,
    };
    let cleanup_paths = [init.clone(), mask.clone()];

    let output = media::cache_dir(host.as_ref())?
        .join(format!("image-gen-{}-{}.png", std::process::id(), stamp()));
    let negative = request.negative_prompt.unwrap_or_default();
    let prompt = request.prompt.trim().to_string();
    let seed = request.seed;

    begin_task().map_err(|error| {
        cleanup(&cleanup_paths);
        error
    })?;
    emit(
        host.as_ref(),
        "preparing",
        Some("加载模型…".into()),
        0.01,
        0.0,
        None,
        Some(steps),
    );
    let host_for_task = Arc::clone(host);
    let cli_for_task = cli.clone();
    let output_for_task = output.clone();
    let init_for_task = init.clone();
    let mask_for_task = mask.clone();
    let negative_for_task = negative.clone();
    let family = entry.family;
    let result = tokio::task::spawn_blocking(move || {
        run(
            &host_for_task,
            device,
            &cli_for_task,
            family,
            spec,
            &files,
            &output_for_task,
            &prompt,
            Some(negative_for_task.as_str()),
            width,
            height,
            steps,
            seed,
            cfg_scale,
            flow_shift,
            strength,
            init_for_task.as_deref(),
            mask_for_task.as_deref(),
            offload,
            vae_tiling,
        )
    })
    .await;
    end_task();
    cleanup(&cleanup_paths);

    match result {
        Ok(Ok(())) => {
            let path = output.to_string_lossy().into_owned();
            emit(
                host.as_ref(),
                "done",
                Some("生成完成".into()),
                1.0,
                0.0,
                None,
                None,
            );
            Ok(ImageGenResult {
                path,
                width,
                height,
            })
        }
        Ok(Err(error)) => {
            let _ = std::fs::remove_file(&output);
            if error.contains("已取消") {
                emit(
                    host.as_ref(),
                    "cancelled",
                    Some("已取消".into()),
                    0.0,
                    0.0,
                    None,
                    None,
                );
                Err("已取消".into())
            } else {
                emit(
                    host.as_ref(),
                    "error",
                    Some(error.clone()),
                    0.0,
                    0.0,
                    None,
                    None,
                );
                Err(error)
            }
        }
        Err(error) => {
            let _ = std::fs::remove_file(&output);
            let message = format!("图像生成任务异常：{error}");
            emit(
                host.as_ref(),
                "error",
                Some(message.clone()),
                0.0,
                0.0,
                None,
                None,
            );
            Err(message)
        }
    }
}

pub fn image_gen_cancel() {
    runtime().cancelled.store(true, Ordering::SeqCst);
    if let Ok(mut slot) = runtime().child.lock() {
        if let Some(child) = slot.as_mut() {
            let _ = child.kill();
        }
    }
}

/// 当前是否有图像生成任务（界面挂载时纠正状态用）。
pub fn image_gen_busy() -> bool {
    runtime().running.load(Ordering::SeqCst)
}

/// 是否有图像任务在跑（视频生成用它避免两边同时抢显存）。
pub fn is_running() -> bool {
    runtime().running.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(model: &str) -> ModelFiles {
        ModelFiles {
            model: Some(PathBuf::from(model)),
            dit: Some(PathBuf::from("dit.gguf")),
            vae: Some(PathBuf::from("ae.safetensors")),
            te: Some(PathBuf::from("te.gguf")),
            te_aux: Some(PathBuf::from("clip_l.safetensors")),
            te_vision: Some(PathBuf::from("mmproj.gguf")),
            tokenizer: Some(PathBuf::from("tokenizer.json")),
        }
    }

    fn args_for(
        family: models::ModelFamily,
        init: Option<&Path>,
        mask: Option<&Path>,
    ) -> Vec<String> {
        let spec = ImageSpec::for_family(family).expect("图像家族都要有规格");
        command_args(
            spec,
            &files("model.safetensors"),
            Path::new("out.png"),
            "a cat",
            Some("blurry"),
            1024,
            1024,
            spec.steps,
            7,
            spec.cfg,
            spec.flow_shift,
            0.6,
            init,
            mask,
            true,
            true,
        )
    }

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|arg| arg == flag)
    }

    fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|index| args.get(index + 1))
            .map(String::as_str)
    }

    #[test]
    fn every_image_family_has_a_spec() {
        for family in [
            models::ModelFamily::Sd15,
            models::ModelFamily::Sdxl,
            models::ModelFamily::ZImageTurbo,
            models::ModelFamily::Flux1Schnell,
            models::ModelFamily::Flux1Kontext,
            models::ModelFamily::QwenImage,
            models::ModelFamily::QwenImageEdit,
            models::ModelFamily::Flux2Klein,
            models::ModelFamily::Flux3Klein,
            models::ModelFamily::QwenImage21,
            models::ModelFamily::MossImage,
        ] {
            let spec = ImageSpec::for_family(family).expect("图像家族都要有规格");
            assert!(spec.steps > 0);
            assert!(spec.multiple >= 16);
            assert!(
                spec.layout == WeightLayout::Single
                    || spec
                        .roles
                        .iter()
                        .any(|role| role.role == "dit" && role.required),
                "{family:?} 缺少 DiT"
            );
            assert!(
                spec.layout == WeightLayout::Single
                    || spec
                        .roles
                        .iter()
                        .any(|role| role.role == "vae" && role.required),
                "{family:?} 缺少 VAE"
            );
        }
        assert!(ImageSpec::for_family(models::ModelFamily::Whisper).is_none());
    }

    #[test]
    fn single_file_models_use_m_and_no_encoders() {
        let args = args_for(models::ModelFamily::Sd15, None, None);
        assert_eq!(args[0], "-M");
        assert_eq!(args[1], "img_gen");
        assert_eq!(value(&args, "-m"), Some("model.safetensors"));
        assert!(!has(&args, "--diffusion-model"));
        assert!(!has(&args, "--vae"));
        assert!(!has(&args, "--llm"));
        assert!(has(&args, "--offload-to-cpu"));
        assert!(has(&args, "--mmap"));
        assert!(has(&args, "--vae-tiling"));
    }

    #[test]
    fn split_models_pick_the_right_encoder_flags() {
        let flux = args_for(models::ModelFamily::Flux1Schnell, None, None);
        assert!(has(&flux, "--diffusion-model"));
        assert!(has(&flux, "--vae"));
        assert_eq!(value(&flux, "--clip_l"), Some("clip_l.safetensors"));
        assert_eq!(value(&flux, "--t5xxl"), Some("te.gguf"));
        assert!(!has(&flux, "--llm"));
        assert_eq!(value(&flux, "--steps"), Some("4"));
        assert_eq!(value(&flux, "--cfg-scale"), Some("1.00"));

        let qwen = args_for(models::ModelFamily::QwenImage, None, None);
        assert_eq!(value(&qwen, "--llm"), Some("te.gguf"));
        assert!(!has(&qwen, "--t5xxl"));
        assert_eq!(value(&qwen, "--flow-shift"), Some("3.00"));

        let edit = args_for(models::ModelFamily::QwenImageEdit, None, None);
        assert_eq!(value(&edit, "--llm"), Some("te.gguf"));
        assert_eq!(value(&edit, "--llm_vision"), Some("mmproj.gguf"));

        // Qwen-Image 2.1 的 flow schedule 随分辨率自动选，不能传固定的 3.0。
        let qwen21 = args_for(models::ModelFamily::QwenImage21, None, None);
        assert_eq!(value(&qwen21, "--llm"), Some("te.gguf"));
        assert_eq!(value(&qwen21, "--llm_vision"), Some("mmproj.gguf"));
        assert!(!has(&qwen21, "--flow-shift"));
        assert_eq!(value(&qwen21, "--cfg-scale"), Some("6.00"));

        // MOSS-Image 必须带外置 Qwen3.5 词表，且不需要视觉投影层。
        let moss = args_for(models::ModelFamily::MossImage, None, None);
        assert_eq!(value(&moss, "--tokenizer"), Some("tokenizer.json"));
        assert!(!has(&moss, "--llm_vision"));
        assert_eq!(value(&moss, "--cfg-scale"), Some("3.00"));

        // FLUX.3 / FLUX.2 klein：Qwen3-VL / Qwen3 走 `--llm`，改图走 `-r` 而不是 mask。
        let flux3 = args_for(models::ModelFamily::Flux3Klein, None, None);
        assert_eq!(value(&flux3, "--llm"), Some("te.gguf"));
        assert!(!has(&flux3, "--llm_vision"));
        assert_eq!(value(&flux3, "--steps"), Some("16"));
    }

    #[test]
    fn image_to_image_passes_init_mask_and_strength() {
        let args = args_for(
            models::ModelFamily::Sd15,
            Some(Path::new("init.png")),
            Some(Path::new("mask.png")),
        );
        assert_eq!(value(&args, "--init-img"), Some("init.png"));
        assert_eq!(value(&args, "--mask"), Some("mask.png"));
        assert_eq!(value(&args, "--strength"), Some("0.60"));
        // 单文件模型没有参考图入口。
        assert!(!has(&args, "-r"));
    }

    #[test]
    fn whole_image_edit_has_init_without_mask() {
        let args = args_for(models::ModelFamily::Sdxl, Some(Path::new("init.png")), None);
        assert_eq!(value(&args, "--init-img"), Some("init.png"));
        assert!(!has(&args, "--mask"));
        assert!(has(&args, "--strength"));
    }

    #[test]
    fn ref_edit_models_only_add_init_when_a_mask_is_painted() {
        let plain = args_for(
            models::ModelFamily::Flux1Kontext,
            Some(Path::new("init.png")),
            None,
        );
        assert_eq!(value(&plain, "-r"), Some("init.png"));
        assert!(!has(&plain, "--init-img"));
        assert!(!has(&plain, "--mask"));

        let masked = args_for(
            models::ModelFamily::QwenImageEdit,
            Some(Path::new("init.png")),
            Some(Path::new("mask.png")),
        );
        assert_eq!(value(&masked, "-r"), Some("init.png"));
        assert_eq!(value(&masked, "--init-img"), Some("init.png"));
        assert_eq!(value(&masked, "--mask"), Some("mask.png"));
        assert!(has(&masked, "--strength"));

        // 新一代指令改图（FLUX.2 / FLUX.3 / Qwen-Image 2.1）同样只把原图当参考。
        for family in [
            models::ModelFamily::Flux2Klein,
            models::ModelFamily::Flux3Klein,
            models::ModelFamily::QwenImage21,
        ] {
            let plain = args_for(family, Some(Path::new("init.png")), None);
            assert_eq!(value(&plain, "-r"), Some("init.png"), "{family:?}");
            assert!(!has(&plain, "--init-img"), "{family:?}");
        }
    }

    #[test]
    fn sd15_inpainting_is_edit_only() {
        let sd = ImageSpec::for_family(models::ModelFamily::Sd15).unwrap();
        assert!(!sd.draw, "SD 1.5 重绘没有文生图能力");
        assert!(
            ImageSpec::for_family(models::ModelFamily::Sdxl)
                .unwrap()
                .draw
        );
        assert!(
            !ImageSpec::for_family(models::ModelFamily::Flux1Kontext)
                .unwrap()
                .draw
        );
        assert!(
            !ImageSpec::for_family(models::ModelFamily::QwenImageEdit)
                .unwrap()
                .draw
        );
        // 新一代图像家族都能文生图 + 指令改图；MOSS 只开文生图（改图要 LoRA）。
        for family in [
            models::ModelFamily::Flux2Klein,
            models::ModelFamily::Flux3Klein,
            models::ModelFamily::QwenImage21,
        ] {
            let spec = ImageSpec::for_family(family).unwrap();
            assert!(spec.draw, "{family:?}");
            assert!(spec.ref_edit, "{family:?}");
        }
        let moss = ImageSpec::for_family(models::ModelFamily::MossImage).unwrap();
        assert!(moss.draw);
        assert!(!moss.ref_edit);
    }

    #[test]
    fn metal_turns_batched_cfg_off() {
        assert_eq!(metal_guard_args("metal"), &["--batched-cfg", "off"]);
        assert!(metal_guard_args("cuda12").is_empty());
        assert!(metal_guard_args("vulkan").is_empty());
        assert!(metal_guard_args("cpu").is_empty());
    }

    #[test]
    fn z_image_metal_disables_the_tensor_api() {
        assert_eq!(
            metal_env("metal", models::ModelFamily::ZImageTurbo),
            Some(("GGML_METAL_TENSOR_DISABLE", "1"))
        );
        assert_eq!(metal_env("metal", models::ModelFamily::Sd15), None);
        assert_eq!(metal_env("cpu", models::ModelFamily::ZImageTurbo), None);
        assert_eq!(metal_env("cuda12", models::ModelFamily::ZImageTurbo), None);
    }

    #[test]
    fn dimensions_are_aligned_per_family() {
        let sd = ImageSpec::for_family(models::ModelFamily::Sd15).unwrap();
        assert_eq!(sd.align(513), 576);
        assert_eq!(sd.align(1024), 1024);
        let flux = ImageSpec::for_family(models::ModelFamily::Flux1Schnell).unwrap();
        assert_eq!(flux.align(513), 528);
        let qwen = ImageSpec::for_family(models::ModelFamily::QwenImage).unwrap();
        assert_eq!(qwen.align(1000), 1024);
    }

    #[test]
    fn preview_density_keeps_about_four_frames() {
        // 不管多少步，整条采样大约 4 张预览；4 步的蒸馏模型每步一张。
        assert_eq!(preview_interval(4), 1);
        assert_eq!(preview_interval(8), 2);
        assert_eq!(preview_interval(20), 5);
        assert_eq!(preview_interval(25), 6);
        assert_eq!(preview_interval(60), 15);
    }

    #[test]
    fn preview_args_use_vae_and_sequential_names() {
        let args = preview_args(20, Path::new("dir/preview-%03d.png"));
        assert_eq!(value(&args, "--preview"), Some("vae"));
        assert_eq!(value(&args, "--preview-interval"), Some("5"));
        assert_eq!(value(&args, "--preview-path"), Some("dir/preview-%03d.png"));
    }

    #[test]
    fn preview_step_reads_the_sequence_number() {
        assert_eq!(preview_step(Path::new("preview-003.png")), Some(3));
        assert_eq!(preview_step(Path::new("preview.png")), None);
        assert_eq!(preview_step(Path::new("preview-abc.png")), None);
    }

    #[test]
    fn parses_step_lines() {        assert_eq!(parse_step("step 3/20", 20), Some((3, 20)));
        assert_eq!(parse_step("[INFO ] 12/20 - 1.2s", 20), Some((12, 20)));
        assert_eq!(parse_step("saved 2/20 images", 20), None);
        assert_eq!(parse_step("step 3/20", 8), None);
    }

    #[test]
    fn roles_pick_the_right_weights_and_do_not_reuse_files() {
        struct Case {
            family: models::ModelFamily,
            names: &'static [&'static str],
            model: Option<&'static str>,
            dit: Option<&'static str>,
            vae: Option<&'static str>,
            te: Option<&'static str>,
            te_aux: Option<&'static str>,
            te_vision: Option<&'static str>,
            tokenizer: Option<&'static str>,
        }
        let cases = [
            Case {
                family: models::ModelFamily::Sd15,
                names: &["sd-v1-5-inpainting.ckpt"],
                model: Some("sd-v1-5-inpainting.ckpt"),
                dit: None,
                vae: None,
                te: None,
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::Sdxl,
                names: &["sd_xl_base_1.0.safetensors"],
                model: Some("sd_xl_base_1.0.safetensors"),
                dit: None,
                vae: None,
                te: None,
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::ZImageTurbo,
                names: &[
                    "z_image_turbo-Q4_K.gguf",
                    "ae.safetensors",
                    "Qwen3-4B-Instruct-2507-Q4_K_M.gguf",
                ],
                model: None,
                dit: Some("z_image_turbo-Q4_K.gguf"),
                vae: Some("ae.safetensors"),
                te: Some("Qwen3-4B-Instruct-2507-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::Flux1Schnell,
                names: &[
                    "flux1-schnell-q4_k.gguf",
                    "ae.safetensors",
                    "clip_l.safetensors",
                    "t5xxl_fp8_e4m3fn.safetensors",
                ],
                model: None,
                dit: Some("flux1-schnell-q4_k.gguf"),
                vae: Some("ae.safetensors"),
                te: Some("t5xxl_fp8_e4m3fn.safetensors"),
                te_aux: Some("clip_l.safetensors"),
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::QwenImageEdit,
                names: &[
                    "Qwen-Image-Edit-2509-Q4_K_M.gguf",
                    "Qwen_Image-VAE.safetensors",
                    "Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf",
                    "mmproj-Qwen2.5-VL-7B-Instruct-Q8_0.gguf",
                ],
                model: None,
                dit: Some("Qwen-Image-Edit-2509-Q4_K_M.gguf"),
                vae: Some("Qwen_Image-VAE.safetensors"),
                te: Some("Qwen2.5-VL-7B-Instruct-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: Some("mmproj-Qwen2.5-VL-7B-Instruct-Q8_0.gguf"),
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::Flux2Klein,
                names: &[
                    "flux-2-klein-4b-Q4_0.gguf",
                    "flux2-vae.safetensors",
                    "Qwen3-4B-Q4_K_M.gguf",
                ],
                model: None,
                dit: Some("flux-2-klein-4b-Q4_0.gguf"),
                vae: Some("flux2-vae.safetensors"),
                te: Some("Qwen3-4B-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::Flux2Klein,
                names: &[
                    "flux-2-klein-9b-Q4_0.gguf",
                    "flux2-vae.safetensors",
                    "Qwen3-8B-Q4_K_M.gguf",
                ],
                model: None,
                dit: Some("flux-2-klein-9b-Q4_0.gguf"),
                vae: Some("flux2-vae.safetensors"),
                te: Some("Qwen3-8B-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::Flux3Klein,
                names: &[
                    "flux3-image-klein-Q4_K.gguf",
                    "flux2-vae.safetensors",
                    "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
                ],
                model: None,
                dit: Some("flux3-image-klein-Q4_K.gguf"),
                vae: Some("flux2-vae.safetensors"),
                te: Some("Qwen3VL-4B-Instruct-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: None,
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::QwenImage21,
                names: &[
                    "qwen_image_2.1-Q4_K.gguf",
                    "qwen_image_2.1_vae_bf16.safetensors",
                    "Qwen3VL-8B-Instruct-Q4_K_M.gguf",
                    "mmproj-Qwen3VL-8B-Instruct-F16.gguf",
                ],
                model: None,
                dit: Some("qwen_image_2.1-Q4_K.gguf"),
                vae: Some("qwen_image_2.1_vae_bf16.safetensors"),
                te: Some("Qwen3VL-8B-Instruct-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: Some("mmproj-Qwen3VL-8B-Instruct-F16.gguf"),
                tokenizer: None,
            },
            Case {
                family: models::ModelFamily::MossImage,
                names: &[
                    "MOSS-Image-SFT-Q4_K.gguf",
                    "flux2-vae.safetensors",
                    "Qwen3.5-9B-Q4_K_M.gguf",
                    "tokenizer_qwen3.5.json",
                ],
                model: None,
                dit: Some("MOSS-Image-SFT-Q4_K.gguf"),
                vae: Some("flux2-vae.safetensors"),
                te: Some("Qwen3.5-9B-Q4_K_M.gguf"),
                te_aux: None,
                te_vision: None,
                tokenizer: Some("tokenizer_qwen3.5.json"),
            },
        ];
        let name_of = |path: &Option<PathBuf>| {
            path.as_ref()
                .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        };
        for (index, case) in cases.iter().enumerate() {
            let dir = std::env::temp_dir()
                .join(format!("aicut-image-roles-{}-{index}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            for name in case.names {
                std::fs::write(dir.join(name), b"").unwrap();
            }
            let spec = ImageSpec::for_family(case.family).expect("图像家族都要有规格");
            let files = spec.resolve(&dir).expect("解析权重文件");
            assert_eq!(name_of(&files.model).as_deref(), case.model);
            assert_eq!(name_of(&files.dit).as_deref(), case.dit);
            assert_eq!(name_of(&files.vae).as_deref(), case.vae);
            assert_eq!(name_of(&files.te).as_deref(), case.te);
            assert_eq!(name_of(&files.te_aux).as_deref(), case.te_aux);
            assert_eq!(name_of(&files.te_vision).as_deref(), case.te_vision);
            assert_eq!(name_of(&files.tokenizer).as_deref(), case.tokenizer);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[cfg(test)]
mod spec_coverage {
    use super::*;

    /// 清单里每个图像模型都必须有规格（尺寸/步数），否则生成时会算不出参数。
    #[test]
    fn every_image_model_has_a_spec() {
        for entry in crate::models::all()
            .iter()
            .filter(|entry| entry.feature == "image-gen")
        {
            assert!(
                ImageSpec::for_family(entry.family).is_some(),
                "{} 缺少图像规格",
                entry.id
            );
        }
    }
}
