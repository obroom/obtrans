//! 配置: `%APPDATA%\ObTrans\config.json`。全部在设置窗口里改, 不用手动编辑。
//! API Key 用 DPAPI 加密后再存 (只有当前 Windows 用户能解开), 文件里不是明文。

use std::path::PathBuf;
use std::sync::Mutex;

use obtrans_core::{Engine, Kind};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// 快捷键: 修饰键 (RegisterHotKey 的 MOD_*: Alt 1, Ctrl 2, Shift 4, Win 8) << 8 | 虚拟键码; 0 = 没设
pub type Hotkey = u32;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: Hotkey,
    /// 截图翻译: 框到的文字放进翻译窗口
    pub ocr_hotkey: Hotkey,
    /// 屏幕翻译: 译文直接显示在屏幕上原文的位置
    pub screen_hotkey: Hotkey,
    /// 当前用哪个引擎: "google" 或某个服务的 id
    pub engine: String,
    /// 用户加的 AI 服务, 顺序 = 引擎下拉里的顺序
    pub services: Vec<Service>,
    /// 翻译窗口没最大化时的位置和大小 (x, y, w, h, 工作区坐标, 即 GetWindowPlacement 的 rcNormalPosition); 全 0 = 还没存过
    pub window: [i32; 4],
    /// 原文框占两个文本框总高的多少 (中间那条能拖)
    pub split: f32,
    /// 翻译方向: "auto" = 自动判断, "en" = 英译中, "zh" = 中译英 (存的是原文的语言)
    pub direction: String,
    /// 翻译窗口里原文、译文两个框的字号 (磅); 界面上的按钮、菜单不跟着变
    pub font_size: u32,
}

/// 一个 AI 服务。不分厂家, 只分接口格式: DeepSeek / OpenAI / 本机的模型都是 OpenAI 兼容, Claude 是 Anthropic
#[derive(Clone, Serialize, Deserialize)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default, serialize_with = "seal", deserialize_with = "unseal")]
    pub key: String,
    #[serde(default)]
    pub model: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: 0x0354,     // Ctrl+Alt+T
            ocr_hotkey: 0x034F, // Ctrl+Alt+O
            screen_hotkey: 0x0350, // Ctrl+Alt+P
            engine: "google".into(),
            services: Vec::new(),
            window: [0; 4],
            split: 0.4,
            direction: "auto".into(),
            font_size: 12,
        }
    }
}

/// 设置里能选的字号 (磅)
pub const FONT_SIZES: [u32; 9] = [10, 11, 12, 13, 14, 16, 18, 20, 24];

/// 「添加服务」的预设: (名称, 接口格式, 地址, 模型)。只是帮着先填好, 加完什么都能改
pub const PRESETS: [(&str, Kind, &str, &str); 4] = [
    ("DeepSeek", Kind::OpenAi, "https://api.deepseek.com", "deepseek-chat"),
    ("OpenAI", Kind::OpenAi, "https://api.openai.com/v1", ""),
    ("Claude", Kind::Anthropic, "https://api.anthropic.com", "claude-opus-5-5"),
    ("其他 OpenAI 兼容服务", Kind::OpenAi, "", ""),
];

impl Config {
    /// 三个快捷键, 按设置里的顺序: 0 翻译窗口, 1 截图翻译, 2 屏幕翻译
    pub fn hotkeys(&mut self) -> [&mut Hotkey; 3] {
        [&mut self.hotkey, &mut self.ocr_hotkey, &mut self.screen_hotkey]
    }
    pub fn service(&self, id: &str) -> Option<&Service> {
        self.services.iter().find(|s| s.id == id)
    }
    pub fn service_mut(&mut self, id: &str) -> Option<&mut Service> {
        self.services.iter_mut().find(|s| s.id == id)
    }
    /// 按第 i 个预设加一个服务, 返回它的 id
    pub fn add_service(&mut self, preset: usize) -> String {
        let (name, kind, base_url, model) = PRESETS[preset];
        let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let id = format!("s{millis}");
        self.services.push(Service { id: id.clone(), name: name.into(), kind, base_url: base_url.into(), key: String::new(), model: model.into() });
        id
    }
    pub fn remove_service(&mut self, id: &str) {
        self.services.retain(|s| s.id != id);
        if self.engine == id {
            self.engine = "google".into();
        }
    }
    /// 引擎下拉里的 (id, 显示名): Google 一直在最前面, 后面是加过的服务
    pub fn engines(&self) -> Vec<(String, String)> {
        std::iter::once(("google".to_string(), "Google".to_string())).chain(self.services.iter().map(|s| (s.id.clone(), s.name.clone()))).collect()
    }
    /// 用户定死的原文语言; None = 自动判断
    pub fn forced_lang(&self) -> Option<obtrans_core::Lang> {
        match self.direction.as_str() {
            "en" => Some(obtrans_core::Lang::En),
            "zh" => Some(obtrans_core::Lang::Zh),
            _ => None,
        }
    }
    /// id 对应的引擎; 找不到 (被删了) 就当 Google
    pub fn engine_of(&self, id: &str) -> Engine {
        match self.service(id) {
            Some(s) => Engine { kind: s.kind, base_url: s.base_url.clone(), key: s.key.clone(), model: s.model.clone() },
            None => Engine::google(),
        }
    }
}

pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("ObTrans")
}

fn path() -> PathBuf {
    dir().join("config.json")
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

/// 当前配置的一份拷贝 (第一次调用时读文件; 文件没有或坏了就用默认值)
pub fn get() -> Config {
    let mut g = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| std::fs::read_to_string(path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()).clone()
}

/// 改配置并存盘
pub fn update(f: impl FnOnce(&mut Config)) {
    let mut cfg = get();
    f(&mut cfg);
    let _ = std::fs::create_dir_all(dir());
    match serde_json::to_string_pretty(&cfg) {
        Ok(s) => {
            if let Err(e) = std::fs::write(path(), s) {
                log::warn!("config: write failed: {e}");
            }
        }
        Err(e) => log::warn!("config: serialize failed: {e}"),
    }
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(cfg);
}

// ───────────── API Key 加密 (DPAPI) ─────────────

fn seal<S: Serializer>(key: &str, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&protect(key).unwrap_or_default())
}

fn unseal<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    // 解不开 (换了电脑 / 换了用户) 就当没填, 让用户重新填一次
    Ok(unprotect(&String::deserialize(d)?).unwrap_or_default())
}

fn dpapi(input: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData};
    let inb = CRYPT_INTEGER_BLOB { cbData: input.len() as u32, pbData: input.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt { CryptProtectData(&inb, None, None, None, None, 0, &mut out) } else { CryptUnprotectData(&inb, None, None, None, None, 0, &mut out) }.ok()?;
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Some(v)
    }
}

/// 明文 → 十六进制的密文; 空串还是空串
fn protect(plain: &str) -> Option<String> {
    if plain.is_empty() {
        return Some(String::new());
    }
    Some(dpapi(plain.as_bytes(), true)?.iter().map(|b| format!("{b:02x}")).collect())
}

fn unprotect(hex: &str) -> Option<String> {
    if hex.is_empty() {
        return Some(String::new());
    }
    let bytes: Option<Vec<u8>> = (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
    String::from_utf8(dpapi(&bytes?, false)?).ok()
}

// ───────────── 开机启动 (注册表, 不进配置文件) ─────────────

const RUN_KEY: windows::core::PCWSTR = windows::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_NAME: windows::core::PCWSTR = windows::core::w!("ObTrans");

pub fn autostart() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

pub fn set_autostart(on: bool) {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            // --tray: 开机时只进托盘, 不弹窗口
            let cmd = obui::win::wide(&format!("\"{}\" --tray", exe.display()));
            let _ = RegSetKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME, REG_SZ.0, Some(cmd.as_ptr() as *const _), (cmd.len() * 2) as u32);
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_NAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_not_stored_in_plain_text() {
        let mut cfg = Config::default();
        let id = cfg.add_service(2);
        cfg.service_mut(&id).unwrap().key = "sk-ant-secret-123".into();
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(!json.contains("sk-ant-secret-123"), "{json}");
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back.service(&id).unwrap().key, "sk-ant-secret-123");
        // 密文被改坏 / 不是十六进制: 当没填, 不崩
        assert_eq!(unprotect("zz"), None);
        assert_eq!(unprotect("00ff"), None);
    }

    #[test]
    fn services_become_engines() {
        let mut cfg = Config::default();
        assert_eq!(cfg.engines(), vec![("google".to_string(), "Google".to_string())]);
        let claude = cfg.add_service(2);
        std::thread::sleep(std::time::Duration::from_millis(2)); // id 按毫秒取, 隔开一点
        let local = cfg.add_service(3);
        cfg.service_mut(&local).unwrap().name = "本机".into();
        assert_eq!(cfg.engines().iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(), ["Google", "Claude", "本机"]);
        let e = cfg.engine_of(&claude);
        assert_eq!((e.kind, e.model.as_str(), e.base_url.as_str()), (Kind::Anthropic, "claude-opus-5-5", "https://api.anthropic.com"));
        // 删掉正在用的那个: 退回 Google
        cfg.engine = claude.clone();
        cfg.remove_service(&claude);
        assert_eq!((cfg.engine.as_str(), cfg.engine_of(&claude).kind, cfg.services.len()), ("google", Kind::Google, 1));
    }
}
