//! English UI. The source strings stay Russian; on output `tr` swaps them for English:
//! an exact phrase, a template with `{}` holes, phrases split by " · ", or a line made only of
//! known words (units, months, plural nouns). Anything else — commit titles, track names,
//! chat text — is user content and passes through untouched.
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

static EN: AtomicBool = AtomicBool::new(false);

pub fn set_en(on: bool) {
    if EN.swap(on, Ordering::Relaxed) != on {
        CACHE.with(|c| c.borrow_mut().clear());
    }
}

pub fn en() -> bool {
    EN.load(Ordering::Relaxed)
}

fn cyrillic(s: &str) -> bool {
    s.chars().any(|c| matches!(c, 'А'..='я' | 'Ё' | 'ё'))
}

thread_local! {
    static CACHE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// The text as the user should see it.
pub fn tr(s: &str) -> Cow<'_, str> {
    if !en() || !cyrillic(s) {
        return Cow::Borrowed(s);
    }
    if let Some(hit) = CACHE.with(|c| c.borrow().get(s).cloned()) {
        return Cow::Owned(hit);
    }
    let out = translate(s, 0);
    // For checking translations: CINOTCH_I18N_MISS=<file> collects lines left in Russian.
    if out == s {
        if let Some(p) = std::env::var_os("CINOTCH_I18N_MISS") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
                let _ = writeln!(f, "{s}");
            }
        }
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 4096 {
            c.clear();
        }
        c.insert(s.to_string(), out.clone());
    });
    Cow::Owned(out)
}

fn dict() -> &'static HashMap<&'static str, &'static str> {
    static D: OnceLock<HashMap<&str, &str>> = OnceLock::new();
    D.get_or_init(|| DICT.iter().copied().collect())
}

struct Pat {
    lits: Vec<&'static str>,
    /// Per hole: free text (a name, a path) or only known words and numbers.
    free: Vec<bool>,
    en: &'static str,
}

/// «{}» — a hole for numbers and known words, «{*}» — a hole for anything (names, paths).
fn parse(ru: &'static str, en: &'static str) -> Pat {
    let (mut lits, mut free) = (Vec::new(), Vec::new());
    let mut rest = ru;
    loop {
        let a = rest.find("{}");
        let b = rest.find("{*}");
        let (i, len, f) = match (a, b) {
            (Some(a), Some(b)) if b < a => (b, 3, true),
            (Some(a), _) => (a, 2, false),
            (None, Some(b)) => (b, 3, true),
            (None, None) => break,
        };
        lits.push(&rest[..i]);
        free.push(f);
        rest = &rest[i + len..];
    }
    lits.push(rest);
    Pat { lits, free, en }
}

fn pats() -> &'static [Pat] {
    static P: OnceLock<Vec<Pat>> = OnceLock::new();
    P.get_or_init(|| {
        let mut v: Vec<Pat> = PATTERNS.iter().map(|(ru, en)| parse(ru, en)).collect();
        // The most specific template wins: more fixed text first.
        v.sort_by_key(|p| std::cmp::Reverse(p.lits.iter().map(|l| l.len()).sum::<usize>()));
        v
    })
}

fn translate(s: &str, depth: u8) -> String {
    if !cyrillic(s) || depth > 6 {
        return s.to_string();
    }
    if let Some(e) = dict().get(s) {
        return e.to_string();
    }
    // Keep the edges: "  текст " and "текст…"-like decorations around a known phrase.
    let t = s.trim();
    if t.len() != s.len() {
        if let Some(e) = dict().get(t) {
            return s.replacen(t, e, 1);
        }
    }
    for p in pats() {
        if let Some(caps) = matches(s, &p.lits) {
            // A strict hole holding unknown Russian means this is someone's text, not our template.
            let foreign = caps.iter().zip(&p.free).any(|(c, free)| !free && cyrillic(c) && translate(c, depth + 1) == *c);
            if !foreign {
                return fill(p.en, &caps, depth);
            }
        }
    }
    if s.contains(" · ") {
        return s.split(" · ").map(|part| translate(part, depth + 1)).collect::<Vec<_>>().join(" · ");
    }
    words(s).unwrap_or_else(|| s.to_string())
}

/// A line made only of known words and non-Cyrillic tokens: «3 дек», «5 мин», «пн 14:30».
fn words(s: &str) -> Option<String> {
    let mut out = Vec::new();
    for w in s.split(' ') {
        if !cyrillic(w) {
            out.push(w.to_string());
            continue;
        }
        let core = w.trim_end_matches([',', '.', ':', ';']);
        let tail = &w[core.len()..];
        out.push(format!("{}{tail}", WORDS.iter().chain(DICT.iter()).find(|(r, _)| *r == core)?.1));
    }
    Some(out.join(" "))
}

fn matches<'a>(s: &'a str, lits: &[&str]) -> Option<Vec<&'a str>> {
    let first = lits[0];
    let rest = s.strip_prefix(first)?;
    let mut caps = Vec::new();
    if go(rest, &lits[1..], &mut caps) {
        Some(caps)
    } else {
        None
    }
}

fn go<'a>(s: &'a str, lits: &[&str], caps: &mut Vec<&'a str>) -> bool {
    let Some((lit, more)) = lits.split_first() else { return s.is_empty() };
    if more.is_empty() {
        // The last piece is the suffix: the hole takes everything before it.
        if s.len() > lit.len() && s.ends_with(lit) {
            caps.push(&s[..s.len() - lit.len()]);
            return true;
        }
        return false;
    }
    let mut from = 1;
    while from <= s.len() {
        if !s.is_char_boundary(from) {
            from += 1;
            continue;
        }
        let Some(i) = s[from..].find(lit) else { return false };
        let at = from + i;
        caps.push(&s[..at]);
        if go(&s[at + lit.len()..], more, caps) {
            return true;
        }
        caps.pop();
        from = at + 1;
    }
    false
}

fn fill(en: &str, caps: &[&str], depth: u8) -> String {
    let mut out = String::new();
    let mut next = 0;
    let mut rest = en;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let Some(j) = after.find('}') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let k = if j == 0 {
            next += 1;
            next - 1
        } else {
            after[..j].parse().unwrap_or(usize::MAX)
        };
        if let Some(c) = caps.get(k) {
            out.push_str(&translate(c, depth + 1));
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out
}

const PATTERNS: &[(&str, &str)] = &[
    ("Картинка {}×{}", "Image {}×{}"),
    ("{} файла: {*}", "{} files: {}"),
    ("{} файлов: {*}", "{} files: {}"),
    ("щелчок — скопировать снова · {*} — выбрать и вставить · хранится только в памяти", "click to copy again · {} — pick and paste · kept in memory only"),
    ("{} · пик {}%", "{} · peak {}%"),
    ("{} Гбит/с", "{} Gbit/s"),
    ("{} Мбит/с", "{} Mbit/s"),
    ("{*} · нужно решение", "{} · needs a decision"),
    ("{*} · обезврежено", "{} · neutralized"),
    ("{*} · откройте на телефоне в той же Wi-Fi", "{} · open on a phone on the same Wi-Fi"),
    ("{} угроз", "{} threats"),
    ("{} за неделю", "{} this week"),
    ("Антивирус: находок {}", "Antivirus: {} detections"),
    ("Соединения · {}", "Connections · {}"),
    ("Порты · {}", "Ports · {}"),
    ("внешний IP {*}", "public IP {}"),
    ("готово за {*}", "done in {} s"),
    ("громкость {*} — только этой программы; колесо мыши тоже меняет", "{} volume — this app only; the mouse wheel works too"),
    ("код {*}", "exit code {}"),
    ("не запустилось: {*}", "didn't start: {}"),
    ("нет такой папки: {*}", "no such folder: {}"),
    ("общий буфер включён · порт {}", "shared clipboard on · port {}"),
    ("общий буфер: отправлено ({}) · {*}", "shared clipboard: sent ({}) · {}"),
    ("общий буфер: дошло {} из {} — другой компьютер выключен или CiNotch там не запущен · {*}", "shared clipboard: {} of {} delivered — the other PC is off or CiNotch isn't running there · {}"),
    ("общий буфер: задайте код (не короче 6 знаков)", "shared clipboard: set a code (6+ characters)"),
    ("общий буфер: {*}", "shared clipboard: {}"),
    ("порт {} занят: {*}", "port {} is busy: {}"),
    ("порт {} · Enter — сохранить поле", "port {} · Enter — save the field"),
    ("прокси · {*}", "proxy · {}"),
    ("VPN · {*}", "VPN · {}"),
    ("шлюз {*}", "gateway {}"),
    ("щёлкните «Плитки», чтобы выбрать{*}", "click “Tiles” to choose{}"),
    ("этот компьютер: {*} · нет сети", "this PC: {} · offline"),
    ("этот компьютер: {*} · {*}", "this PC: {} · {}"),
    ("↓ ещё {} строк ниже", "↓ {} more lines below"),
    ("Буфер с {*}", "Clipboard from {}"),
    ("Стоп · {} с", "Stop · {} s"),
    ("лимиты на {} · колесо — ещё плитки", "limits for {} · wheel — more tiles"),
    ("лимиты Claude Code · обновлено только что · колесо — ещё плитки", "Claude Code limits · just updated · wheel — more tiles"),
    ("‹ {} ›", "‹ {} ›"),
    ("Файл: {*}", "File: {}"),
    ("Правка: {*}", "Edit: {}"),
    ("Прочитал: {*}", "Read: {}"),
    ("Поиск: {*}", "Search: {}"),
    ("Папка: {*}", "Folder: {}"),
    ("GitHub ответил {*}", "GitHub replied {}"),
    ("ответ {}", "response {}"),
    ("не работает: {*}", "down: {}"),
    ("{*} и ещё {}", "{} and {} more"),
    ("горячая клавиша {*} занята другой программой", "hotkey {} is taken by another app"),
    ("не понял горячую клавишу «{*}»", "can't read hotkey “{}”"),
    ("{*} занято", "{} is taken"),
    ("{*}+Пробел", "{}+Space"),
    ("{*} — включить", "{} — turn on"),
    ("{*} — выключить", "{} — turn off"),
    ("{*} скопирован", "{} copied"),
    ("CiNotch {*} — новее нет", "CiNotch {} — nothing newer"),
    ("Скачиваю CiNotch {*}", "Downloading CiNotch {}"),
    ("Через {} мин: {*}", "In {} min: {}"),
    ("Вышла CiNotch {*}", "CiNotch {} is out"),
    ("{*} просит: {*}", "{} asks: {}"),
    ("Открываю {} {}", "Opening {} {}"),
    (":{} остановлен", ":{} stopped"),
    (":{} не остановить", "can't stop :{}"),
    ("Таймер на {} мин", "Timer for {} min"),
    ("хуки Claude Code: {*}", "Claude Code hooks: {}"),
    ("Прошлая сессия: {} {}", "Previous session: {} {}"),
    ("Не получилось установить: {*}", "Couldn't install: {}"),
    ("5ч {}%", "5h {}%"),
    ("неделя {}%", "week {}%"),
    ("идёт {}", "running {}"),
    ("{} {} за год", "{} {} this year"),
    ("Серия сейчас {} {}", "Current streak {} {}"),
    ("самая длинная {} {}", "longest {} {}"),
    ("Серия {} {}", "Streak {} {}"),
    ("рекорд {} {}", "best {} {}"),
    ("на GitHub с {} года", "on GitHub since {}"),
    ("{} с — потом спросит терминал", "{} s — then the terminal asks"),
    ("шаг {} из {}", "step {} of {}"),
    ("осталось ~{}", "~{} left"),
    ("дольше обычного на {}", "{} longer than usual"),
    ("в очереди {}", "queued {}"),
    ("упал: {*}", "failed: {}"),
    ("успешно {} из {} шагов", "{} of {} steps passed"),
    ("обычно ~{}", "usually ~{}"),
    ("думает {} с", "thinking {} s"),
    ("{*} пишет…", "{} is writing…"),
    ("ответ за {} с", "replied in {} s"),
    ("{*} — открыть и закрыть", "{} — open and close"),
    ("до {}", "until {}"),
    ("загрузка {}%", "load {}%"),
    ("лимиты на {}", "limits for {}"),
    ("обновлено {}", "updated {}"),
    ("{} назад", "{} ago"),
    ("работают: {}", "working: {}"),
    ("ждут: {}", "waiting: {}"),
    ("ещё {}", "{} more"),
    ("контекст {}%", "context {}%"),
    ("не отвечает: {*}", "down: {}"),
    ("{}/{} работают", "{}/{} up"),
    ("работают {} из {}", "{} of {} up"),
    ("{} из {}", "{} of {}"),
    ("Наведите курсор на любую точку экрана и нажмите {*} — цвет скопируется", "Point at anything on screen and press {} — the color is copied"),
    ("{*} — цвет под курсором", "{} — color under the cursor"),
    ("экран {}", "screen {}"),
    ("Экран {}", "Screen {}"),
    ("{} шт.", "{}"),
    ("есть {}", "{} available"),
    ("Отклонено в CiNotch: {*}", "Denied in CiNotch: {}"),
    ("лимиты недоступны ({*})", "limits unavailable ({})"),
    ("не записать: {*}", "can't write: {}"),
    ("не подвинуть старую версию: {*}", "can't move the old version: {}"),
    ("не поставить новую версию: {*}", "can't put the new version in place: {}"),
    ("токен GitHub из git: {*}", "GitHub token from git: {}"),
    ("git не запустился: {*}", "git didn't start: {}"),
    ("резервная копия: {*}", "backup: {}"),
    ("папка настроек: {*}", "settings folder: {}"),
    ("settings.json не разобрать (символ {*})", "can't parse settings.json (char {})"),
    ("settings.json: hooks.{*} — не массив", "settings.json: hooks.{} is not an array"),
];

/// Small words for lines made of words only (never applied to a whole unknown sentence).
const WORDS: &[(&str, &str)] = &[
    ("потоков", "threads"),
    ("мин", "min"),
    ("ч", "h"),
    ("с", "s"),
    ("д", "d"),
    ("дн", "d"),
    ("мс", "ms"),
    ("ГБ", "GB"),
    ("МБ", "MB"),
    ("КБ", "KB"),
    ("МБ/с", "MB/s"),
    ("КБ/с", "KB/s"),
    ("Вт", "W"),
    ("из", "of"),
    ("янв", "Jan"),
    ("фев", "Feb"),
    ("мар", "Mar"),
    ("апр", "Apr"),
    ("май", "May"),
    ("июн", "Jun"),
    ("июл", "Jul"),
    ("авг", "Aug"),
    ("сен", "Sep"),
    ("окт", "Oct"),
    ("ноя", "Nov"),
    ("дек", "Dec"),
];

const DICT: &[(&str, &str)] = &[
    // 0.5: system tiles, network, shared clipboard, terminal, music.
    ("Буфер обмена", "Clipboard"),
    ("↑ ↓ — выбрать · Enter или 1–9 — вставить туда, где вы были · Delete — убрать · Esc — закрыть", "↑ ↓ — pick · Enter or 1–9 — paste where you were · Delete — remove · Esc — close"),
    ("Скопируйте текст, картинку или файлы где угодно — в программе, по RDP, в виртуалке — они появятся здесь (пароли из менеджеров паролей не попадают)", "Copy text, an image or files anywhere — in an app, over RDP, in a VM — and they show up here (passwords from password managers are skipped)"),
    ("Claude Code в терминале не входил — лимиты придут из строки состояния", "Claude Code in the terminal hasn't signed in — limits will come from the status line"),
    ("вход Claude Code в терминале устарел — обновится после запуска claude", "the terminal Claude Code login is stale — it refreshes after you run claude"),
    (" · базы устарели", " · signatures out of date"),
    (" · защита выкл", " · protection off"),
    (" · колесо — ещё плитки", " · wheel — more tiles"),
    ("Claude выключен — вместо колец три колонки плиток", "Claude is off — three columns of tiles instead of the rings"),
    ("Claude выключен целиком: нет вкладок «Сессии» и «Спросить Claude», нет кольца лимита, чёлка не читает вход Claude и не обращается к Anthropic. Пользуетесь ChatGPT, Antigravity или другим помощником — оставьте так.", "Claude is fully off: no Sessions or Ask Claude tabs, no limit ring, the notch doesn't read the Claude login and never calls Anthropic. Using ChatGPT, Antigravity or another assistant — leave it off."),
    ("Claude Code", "Claude Code"),
    ("NVIDIA: нагрев, загрузка, ватты", "NVIDIA: heat, load, watts"),
    ("VPN включён", "VPN connected"),
    ("VPN отключён", "VPN disconnected"),
    ("Прокси включён", "Proxy on"),
    ("Прокси отключён", "Proxy off"),
    ("Адрес в локальной сети", "Local network address"),
    ("Антивирус", "Antivirus"),
    ("Антивирус нашёл угрозу", "Antivirus found a threat"),
    ("Без перезагрузки", "Uptime"),
    ("Ввести", "Enter"),
    ("Диски", "Disks"),
    ("Код связки", "Pairing code"),
    ("Компьютеры", "Computers"),
    ("Лимит Claude", "Claude limit"),
    ("Не получилось узнать внешний IP", "Couldn't get the public IP"),
    ("Нет подключения к сети", "No network connection"),
    ("Новый", "New"),
    ("Общий буфер", "Shared clipboard"),
    ("Общий буфер · вкл", "Shared clipboard · on"),
    ("Остров: VPN включился или отключился", "Island: VPN connected or disconnected"),
    ("Остров: антивирус что-то нашёл", "Island: antivirus found something"),
    ("ПК", "PC"),
    ("Плитки не выбраны — нажмите «Плитки» вверху", "No tiles chosen — press “Tiles” at the top"),
    ("По фильтру ничего — сотрите его крестиком", "Nothing matches the filter — clear it with the ✕"),
    ("Показывать рутину", "Show routine"),
    ("Программы", "Apps"),
    ("Программы сейчас никуда не подключены", "No app is connected anywhere right now"),
    ("Рутина видна", "Routine shown"),
    ("Рутина скрыта", "Routine hidden"),
    ("Скопировать", "Copy"),
    ("Соединения", "Connections"),
    ("Ссылка для телефона", "Link for phone"),
    ("Ссылка скопирована", "Link copied"),
    ("Терминал", "Terminal"),
    ("Узнать внешний IP", "Get public IP"),
    ("Ядра", "Cores"),
    ("Фильтр: node  3000  !chrome", "Filter: node  3000  !chrome"),
    ("адрес в локальной сети, шлюз, DNS", "local address, gateway, DNS"),
    ("адреса через запятую: 192.168.1.50, server.local", "addresses, comma-separated: 192.168.1.50, server.local"),
    ("без VPN", "no VPN"),
    ("включить обратно можно здесь же", "you can turn it back on right here"),
    ("включён", "on"),
    ("включён ли туннель или прокси", "whether a tunnel or proxy is on"),
    ("выключенный раздел не опрашивается · значок шестерёнки — вернуться", "a section that's off isn't polled · gear icon — back"),
    ("другой компьютер", "another PC"),
    ("загрузка каждого потока", "load per thread"),
    ("заряд и питание", "charge and power"),
    ("из истории", "from history"),
    ("интернет", "internet"),
    ("какая программа куда подключена", "which app connects where"),
    ("код с другого компьютера", "code from the other PC"),
    ("кольца 5 часов и недели", "5-hour and weekly rings"),
    ("команда выполняется… можно набрать следующую", "running… you can type the next one"),
    ("команда… например: git status", "command… e.g. git status"),
    ("кто грузит процессор", "who loads the CPU"),
    ("кто слушает порты: dev-серверы, базы", "who listens on ports: dev servers, databases"),
    ("локальная сеть", "local network"),
    ("не добавлены — щёлкните, чтобы ввести адрес", "none yet — click to enter an address"),
    ("нет", "none"),
    ("нет — нажмите «Новый»", "none — press “New”"),
    ("обезврежено", "neutralized"),
    ("остановлено", "stopped"),
    ("память видеокарты", "graphics memory"),
    ("перемешивание включено", "shuffle on"),
    ("перемешивание выключено", "shuffle off"),
    ("повтор трека · щелчок — выключить", "repeat track · click — off"),
    ("повтор списка · щелчок — повтор трека", "repeat list · click — repeat track"),
    ("повтор выключен · щелчок — повторять список", "repeat off · click — repeat list"),
    ("повтор трека: в конце чёлка вернёт в начало", "repeat track: the notch rewinds it at the end"),
    ("повтор трека — плеер не умеет, чёлка вернёт в начало сама", "repeat track — the player can't, so the notch rewinds it"),
    ("плиток больше, чем влезает, — колесо листает", "more tiles than fit — the wheel scrolls"),
    ("по загрузке процессора", "by CPU load"),
    ("прокси", "proxy"),
    ("прямое подключение", "direct connection"),
    ("свободно", "free"),
    ("свободное место", "free space"),
    ("свои команды, как xbar", "your own commands, like xbar"),
    ("системный", "system"),
    ("системный прокси", "system proxy"),
    ("скорость приёма и отдачи", "download and upload speed"),
    ("службы, Docker, IDE", "services, Docker, IDEs"),
    ("служебное", "system"),
    ("служебный", "system"),
    ("температура и загрузка", "temperature and load"),
    ("узнаю внешний IP…", "getting public IP…"),
    ("цвет под курсором", "color under the cursor"),
    ("чисто", "clean"),
    ("щелчок — скопировать адрес", "click — copy the address"),
    ("Windows", "Windows"),
    ("команды с подсказками", "commands with hints"),
    ("Пишите команды, как в PowerShell: ls, git status, ping 8.8.8.8, winget upgrade --all. Папка запоминается между командами. Tab — дописать серую подсказку, ↑ ↓ — прошлые команды, Ctrl+C — остановить, Ctrl+L — очистить.", "Type commands as in PowerShell: ls, git status, ping 8.8.8.8, winget upgrade --all. The folder is kept between commands. Tab — accept the grey hint, ↑ ↓ — previous commands, Ctrl+C — stop, Ctrl+L — clear."),
    ("Enter — выполнить · Tab — дописать · ↑ ↓ — история · Ctrl+C — стоп · Ctrl+L — очистить", "Enter — run · Tab — complete · ↑ ↓ — history · Ctrl+C — stop · Ctrl+L — clear"),
    ("Поставьте CiNotch на сервер (RDP) или в виртуалку, введите там тот же код и адрес этого компьютера. Скопировали на одном — вставляйте на другом. Текст идёт напрямую по сети, зашифрован; пароли из менеджеров паролей не отправляются. Windows один раз спросит про брандмауэр.", "Install CiNotch on the server (RDP) or in the VM, enter the same code there and this PC's address. Copy on one — paste on the other. Text goes straight over the network, encrypted; passwords from password managers are never sent. Windows will ask about the firewall once."),
    ("список файлов", "list files"),
    ("перейти в папку", "go to a folder"),
    ("на папку выше", "up one folder"),
    ("создать папку", "make a folder"),
    ("показать файл", "show a file"),
    ("очистить экран", "clear the screen"),
    ("адреса сети", "network addresses"),
    ("проверить связь", "check connectivity"),
    ("путь до адреса", "route to a host"),
    ("узнать IP по имени", "look up an IP"),
    ("запущенные программы", "running programs"),
    ("закрыть программу", "close a program"),
    ("службы Windows", "Windows services"),
    ("проверить порт", "test a port"),
    ("найти файлы", "find files"),
    ("следить за логом", "follow a log"),
    ("копировать", "copy"),
    ("переместить", "move"),
    ("удалить", "delete"),
    ("открыть папку в проводнике", "open folder in Explorer"),
    ("открыть папку в VS Code", "open folder in VS Code"),
    ("обновить все программы", "update all apps"),
    ("сведения о системе", "system info"),
    ("кто я в системе", "who am I"),
    ("что изменено", "what changed"),
    ("добавить всё", "stage everything"),
    ("сохранить изменения", "commit changes"),
    ("отправить на сервер", "push"),
    ("забрать с сервера", "pull"),
    ("последние коммиты", "recent commits"),
    ("что поменялось", "the diff"),
    ("перейти на ветку", "switch branch"),
    ("новая ветка", "new branch"),
    ("убрать изменения в сторону", "stash changes"),
    ("скачать репозиторий", "clone a repo"),
    ("ветки", "branches"),
    ("поставить зависимости", "install dependencies"),
    ("запустить скрипт", "run a script"),
    ("запустить", "start"),
    ("тесты", "tests"),
    ("сервер разработки", "dev server"),
    ("собрать", "build"),
    ("собрать и запустить", "build and run"),
    ("проверить", "check"),
    ("советы по коду", "lints"),
    ("сборка для выпуска", "release build"),
    ("что запущено", "what's running"),
    ("поднять проект", "start the project"),
    ("остановить проект", "stop the project"),
    ("логи контейнера", "container logs"),
    ("образы", "images"),
    ("войти в контейнер", "shell into a container"),
    ("найти программу", "find an app"),
    ("поставить", "install"),
    ("обновить всё", "upgrade everything"),
    ("что установлено", "what's installed"),
    ("виртуальное окружение", "virtual environment"),
    ("зависимости", "dependencies"),
    ("раздать папку по сети", "serve this folder"),
    ("проброс порта", "port forwarding"),
    ("скрипт package.json", "package.json script"),
    // Months and weekdays (long forms for the calm view).
    ("января", "January"),
    ("февраля", "February"),
    ("марта", "March"),
    ("апреля", "April"),
    ("мая", "May"),
    ("июня", "June"),
    ("июля", "July"),
    ("августа", "August"),
    ("сентября", "September"),
    ("октября", "October"),
    ("ноября", "November"),
    ("декабря", "December"),
    ("пн", "Mon"),
    ("вт", "Tue"),
    ("ср", "Wed"),
    ("чт", "Thu"),
    ("пт", "Fri"),
    ("сб", "Sat"),
    ("вс", "Sun"),
    // Plural nouns (util::plural picks «one» or «many» in English).
    ("коммит", "commit"),
    ("коммита", "commits"),
    ("коммитов", "commits"),
    ("день", "day"),
    ("дня", "days"),
    ("дней", "days"),
    ("вклад", "contribution"),
    ("вклада", "contributions"),
    ("вкладов", "contributions"),
    ("вопрос", "question"),
    ("вопроса", "questions"),
    ("вопросов", "questions"),
    ("программа", "app"),
    ("программу", "app"),
    ("программы", "apps"),
    ("программ", "apps"),
    // Background jobs, network, errors.
    ("не запустилась", "failed to start"),
    ("слишком долго", "timed out"),
    ("нет вывода", "no output"),
    ("готово", "done"),
    ("ошибка", "error"),
    ("GitHub не принял ни один найденный токен", "GitHub rejected every token found"),
    ("GitHub не принял токен", "GitHub rejected the token"),
    ("Нет токена GitHub", "No GitHub token"),
    ("адрес не GitHub API", "not a GitHub API address"),
    ("WinHTTP недоступен", "WinHTTP unavailable"),
    ("GitHub: лимит запросов или нет прав", "GitHub: rate limit or no access"),
    ("GitHub: не найдено", "GitHub: not found"),
    ("Не разобрал ответ GitHub", "Couldn't read GitHub's reply"),
    ("Нет организаций GitHub", "No GitHub organizations"),
    ("не найдено", "not found"),
    ("Ошибка в файле workflow", "Workflow file error"),
    ("сбой по странице статуса", "outage on the status page"),
    ("нужен http(s)", "http(s) required"),
    ("нет связи", "no connection"),
    ("в релизе нет контрольной суммы", "the release has no checksum"),
    ("контрольная сумма не читается", "unreadable checksum"),
    ("файл не скачался", "download failed"),
    ("файл повреждён: сумма не сошлась", "file is corrupt: checksum mismatch"),
    ("Отклонено в CiNotch", "Denied in CiNotch"),
    ("вход Claude Code устарел", "Claude Code sign-in expired"),
    ("непонятный ответ про лимиты", "unreadable limits reply"),
    ("в ответе нет лимитов", "no limits in the reply"),
    ("settings.json не в UTF-8", "settings.json is not UTF-8"),
    ("settings.json — не объект", "settings.json is not an object"),
    ("settings.json: hooks — не объект", "settings.json: hooks is not an object"),
    // Install.
    ("CiNotch — CI/CD, музыка и Claude под камерой", "CiNotch — CI/CD, music and Claude under the camera"),
    ("CiNotch удалён: программа, ярлыки, автозапуск и настройки.", "CiNotch removed: app, shortcuts, autostart and settings."),
    (
        "Установить CiNotch?\n\nПрограмма скопируется в вашу папку программ, появятся ярлыки на рабочем столе и в «Пуске», включится запуск вместе с Windows.\n\n«Нет» — просто запустить отсюда.",
        "Install CiNotch?\n\nThe app is copied to your programs folder, gets shortcuts on the desktop and in Start, and starts with Windows.\n\n“No” just runs it from here.",
    ),
    // Island and menu.
    ("Пробел", "Space"),
    ("выкл", "off"),
    ("другая программа уже держит это сочетание", "another app already holds this shortcut"),
    ("Микрофон выключен", "Microphone muted"),
    ("Микрофон включён", "Microphone on"),
    ("Микрофона нет", "No microphone"),
    ("Windows не видит устройство записи", "Windows sees no recording device"),
    ("Последняя версия", "Up to date"),
    ("Не получилось проверить", "Couldn't check"),
    ("нет связи с GitHub", "can't reach GitHub"),
    ("сверю контрольную сумму и перезапущусь", "will verify the checksum and restart"),
    ("Обновление не удалось", "Update failed"),
    ("Windows не дал доступ", "Windows denied access"),
    ("Параметры → Конфиденциальность → Уведомления", "Settings → Privacy → Notifications"),
    ("Уведомления недоступны", "Notifications unavailable"),
    ("щёлкните — подключиться", "click to join"),
    ("щёлкните — обновить", "click to update"),
    ("Не похоже на адрес", "That doesn't look like an address"),
    ("например: example.com или http://10.0.0.5:8080/health", "e.g. example.com or http://10.0.0.5:8080/health"),
    ("Время вышло", "Time's up"),
    ("таймер", "timer"),
    ("Скопировано", "Copied"),
    ("прошлая сессия", "previous session"),
    ("Claude Code подключён", "Claude Code connected"),
    ("новые сессии появятся во вкладке «Сессии»", "new sessions show up in the Sessions tab"),
    ("Не получилось подключить", "Couldn't connect"),
    ("Разрешения — в чёлке", "Permissions — in the notch"),
    ("для новых сессий Claude Code", "for new Claude Code sessions"),
    ("Разрешения — снова в терминале", "Permissions — back in the terminal"),
    ("хук разрешений снят", "permission hook removed"),
    ("Не получилось", "Didn't work"),
    ("нет прав или программа уже закрылась", "no rights, or the app already quit"),
    ("Папки Telegram не принимает — только файлы", "Telegram takes files only, not folders"),
    ("Без звука", "Muted"),
    ("Громкость", "Volume"),
    ("Яркость", "Brightness"),
    ("звук теперь здесь", "sound plays here now"),
    ("Заряжается", "Charging"),
    ("От батареи", "On battery"),
    ("Батарея садится", "Battery low"),
    ("подключите зарядку", "plug in the charger"),
    ("Камера включена", "Camera on"),
    ("Скачивается", "Downloading"),
    ("Скачано — на полке", "Downloaded — on the shelf"),
    ("Скриншот — на полке", "Screenshot — on the shelf"),
    ("потяните его из «Кармана» куда нужно", "drag it out of the Pocket wherever you need"),
    ("Остановить", "Stop"),
    ("Таймер", "Timer"),
    ("Слева", "Left"),
    ("По центру", "Center"),
    ("Справа", "Right"),
    ("Основной экран", "Primary screen"),
    ("Положение", "Position"),
    ("Обновить сейчас", "Refresh now"),
    ("Настройки", "Settings"),
    ("Файл настроек", "Config file"),
    ("Выход", "Quit"),
    ("остаток — в чёлке справа", "time left shows on the right"),
    ("Telegram Desktop не найден", "Telegram Desktop not found"),
    ("Telegram не запустился", "Telegram didn't start"),
    ("Claude закончил", "Claude finished"),
    ("Claude ждёт разрешения", "Claude needs permission"),
    ("Снова работает", "Back up"),
    ("Не отвечает", "Not responding"),
    ("щёлкните, чтобы выбрать и открыть", "click to pick and open"),
    ("Яндекс", "Yandex"),
    ("Медиаплеер", "Media Player"),
    ("Яндекс Музыка", "Yandex Music"),
    // Tabs and views.
    ("музыка и видео", "music and video"),
    ("лимит Claude", "Claude limit"),
    ("температура CPU", "CPU temperature"),
    ("загрузка CPU", "CPU load"),
    ("время", "time"),
    ("Сессии Claude", "Claude sessions"),
    ("Спросить Claude", "Ask Claude"),
    ("Пульс", "Pulse"),
    ("Карман", "Pocket"),
    ("Система", "System"),
    ("Музыка", "Music"),
    ("Инструменты", "Tools"),
    ("в очереди", "queued"),
    ("успешно", "success"),
    ("упал", "failed"),
    ("отменён", "cancelled"),
    ("пропущен", "skipped"),
    ("Нет прогонов", "No runs"),
    ("сейчас", "now"),
    ("Коммиты", "Commits"),
    ("Профиль", "Profile"),
    ("Мои репозитории", "My repositories"),
    ("Идёт сборка", "Build running"),
    ("Последняя сборка", "Last build"),
    ("Прогонов пока нет", "No runs yet"),
    ("Загрузка…", "Loading…"),
    ("Коммитов нет", "No commits"),
    ("GitHub считает активность…", "GitHub is counting activity…"),
    ("меньше", "less"),
    ("больше", "more"),
    ("Загрузка профиля…", "Loading profile…"),
    ("репозитории", "repositories"),
    ("подписчики", "followers"),
    ("вклад за год", "this year"),
    ("Календарь вкладов загружается…", "Loading the contribution calendar…"),
    ("Своих репозиториев нет", "No repositories of your own"),
    ("форк", "fork"),
    ("На полку", "To the shelf"),
    ("В Telegram", "To Telegram"),
    ("Отпустите — положу на полку", "Let go — it goes on the shelf"),
    ("Открываю Telegram…", "Opening Telegram…"),
    ("Выберите чат, кому скинуть", "Pick the chat to send it to"),
    ("На полке", "On the shelf"),
    ("запускается…", "starting…"),
    ("почти готово", "almost done"),
    ("ждёт свободного раннера", "waiting for a free runner"),
    ("все шаги пройдены", "all steps passed"),
    ("Сборок пока не было", "No builds yet"),
    ("ждёт", "waiting"),
    ("Чаты", "Chats"),
    ("Новый чат", "New chat"),
    ("Claude отвечает…", "Claude is replying…"),
    ("Спросите Claude… Enter — отправить, Shift+Enter — новая строка", "Ask Claude… Enter to send, Shift+Enter for a new line"),
    ("Спросите что угодно — или попросите сделать файл", "Ask anything — or ask it to make a file"),
    ("Создай на рабочем столе папку «Скрипты»", "Create a “Scripts” folder on my desktop"),
    ("Объясни, что такое ETag", "Explain what an ETag is"),
    ("Напиши PowerShell, который чистит Temp", "Write PowerShell that cleans Temp"),
    ("Копировать ответ", "Copy answer"),
    ("Здесь будут ваши прошлые чаты", "Your past chats will be here"),
    ("Без названия", "Untitled"),
    ("Сейчас ничего не играет", "Nothing is playing"),
    ("Включите музыку или видео — здесь появятся название, кнопки и перемотка", "Play music or video — the title, buttons and seek bar show up here"),
    ("пауза", "paused"),
    ("прямой эфир или без длительности", "live or no duration"),
    ("5 часов", "5 hours"),
    ("неделя", "week"),
    ("окно обновилось", "window reset"),
    ("Процессор", "CPU"),
    ("Видеокарта", "GPU"),
    ("нет данных NVIDIA", "no NVIDIA data"),
    ("Память", "Memory"),
    ("Видеопамять", "VRAM"),
    ("Сеть", "Network"),
    ("считаю…", "measuring…"),
    ("Батарея", "Battery"),
    ("заряжается", "charging"),
    ("от батареи", "on battery"),
    ("от сети", "plugged in"),
    ("лимиты появятся после первого ответа в Claude Code", "limits appear after the first Claude Code reply"),
    ("лимиты Claude Code", "Claude Code limits"),
    ("только что", "just now"),
    ("сессии", "sessions"),
    ("Разрешить", "Allow"),
    ("Отклонить", "Deny"),
    ("Чёлка покажет, когда агент закончил или ждёт разрешения.", "The notch shows when an agent finishes or needs permission."),
    ("Для этого она добавит свои хуки в настройки Claude Code (~/.claude/settings.json).", "For that it adds its hooks to Claude Code settings (~/.claude/settings.json)."),
    ("Подключить Claude Code", "Connect Claude Code"),
    ("Сессий пока нет — запустите claude в терминале", "No sessions yet — run claude in a terminal"),
    ("работает", "working"),
    ("ждёт вас", "waiting for you"),
    ("закрыта", "closed"),
    ("щелчок по сессии — к её окну", "click a session to jump to its window"),
    ("всё работает", "all up"),
    ("нет ответа", "no response"),
    ("проверяю…", "checking…"),
    ("+ Адрес для проверки: сайт, API, сервер — Enter", "+ Address to check: site, API, server — Enter"),
    ("Раз в минуту чёлка открывает адрес и покажет, если он перестал отвечать.", "Once a minute the notch opens the address and tells you if it stops answering."),
    ("проверка раз в минуту", "checked once a minute"),
    ("ответ 200–399 — живой", "200–399 means up"),
    ("полоска — последние 30 дней", "bar — last 30 days"),
    ("Esc — к списку", "Esc — back to the list"),
    ("Полка", "Shelf"),
    ("Задачи", "Tasks"),
    ("Прошлая сессия", "Last session"),
    ("Буфер", "Clipboard"),
    ("Бросьте сюда файл, текст или ссылку — они лягут на полку", "Drop a file, text or link here — it goes on the shelf"),
    ("Сюда же сами попадут свежие загрузки и скриншоты", "New downloads and screenshots land here too"),
    ("файла уже нет", "file is gone"),
    ("файл", "file"),
    ("ссылка — открыть", "link — open"),
    ("текст — скопировать", "text — copy"),
    ("файл тяните мышью наружу", "drag files out with the mouse"),
    ("текст — щелчок копирует", "click text to copy"),
    ("+ Новая задача — Enter", "+ New task — Enter"),
    ("Список дел: щёлкните в поле сверху и впишите задачу", "To-do list: click the field above and type a task"),
    ("сделанные исчезают через сутки", "done tasks disappear after a day"),
    ("Чёлка запоминает открытые программы. После перезагрузки здесь будет", "The notch remembers open apps. After a reboot you'll see your"),
    ("прошлая сессия — откроете нужное одним нажатием", "previous session here — reopen what you need in one click"),
    ("Открыть выбранные", "Open selected"),
    ("щелчок — убрать или вернуть программу", "click to drop or keep an app"),
    ("серая галочка — уже открыта", "grey tick — already open"),
    // Tools.
    ("Порты", "Ports"),
    ("Пипетка", "Eyedropper"),
    ("Плитки", "Tiles"),
    ("Не спать", "Keep awake"),
    ("Микр. выкл", "Mic off"),
    ("Микрофон", "Microphone"),
    ("Никто не слушает порты — запустите dev-сервер, он появится здесь", "Nothing is listening — start a dev server and it shows up here"),
    ("только этот ПК", "this PC only"),
    ("видно в сети", "visible on the network"),
    ("Точно стоп?", "Really stop?"),
    ("Стоп", "Stop"),
    ("Открыть", "Open"),
    ("«Стоп» закрывает программу, которая держит порт", "“Stop” quits the app holding the port"),
    ("службы Windows скрыты", "Windows services are hidden"),
    ("Пипетка выключена — включите сочетание в настройках, раздел «Клавиши»", "Eyedropper is off — set a shortcut in Settings → Keys"),
    ("щелчок по образцу — скопировать снова", "click a swatch to copy it again"),
    ("Свои плитки — как xbar: команда и как часто её запускать (в секундах).", "Custom tiles, like xbar: a command and how often to run it (in seconds)."),
    ("Открыть файл настроек", "Open config file"),
    ("щелчок по плитке — выполнить сейчас", "click a tile to run it now"),
    ("команды из config.json, ключ widgets", "commands come from config.json, key widgets"),
    ("Скопируйте текст где угодно — он появится здесь (пароли из менеджеров паролей не попадают)", "Copy text anywhere and it appears here (passwords from password managers are skipped)"),
    ("Очистить", "Clear"),
    ("щелчок — скопировать снова", "click to copy again"),
    ("хранится только в памяти", "kept in memory only"),
    // Settings and setup.
    ("Вид", "Look"),
    ("Вкладки", "Tabs"),
    ("Клавиши", "Keys"),
    ("Программа", "App"),
    ("сверху по центру", "top center"),
    ("сверху слева", "top left"),
    ("сверху справа", "top right"),
    ("у левого края", "left edge"),
    ("у правого края", "right edge"),
    ("CI/CD и GitHub", "CI/CD and GitHub"),
    ("прогоны, коммиты, профиль", "runs, commits, profile"),
    ("кто работает, кто ждёт", "who's working, who's waiting"),
    ("чат с Claude Code", "chat with Claude Code"),
    ("сайты и страницы статуса", "sites and status pages"),
    ("полка, буфер, задачи", "shelf, clipboard, tasks"),
    ("железо, сеть, батарея", "hardware, network, battery"),
    ("что играет", "now playing"),
    ("порты, пипетка, свои плитки", "ports, eyedropper, custom tiles"),
    ("основной", "primary"),
    ("Где стоит", "Position"),
    ("Экран", "Screen"),
    ("Ушко слева", "Left ear"),
    ("Ушко справа", "Right ear"),
    ("Язык", "Language"),
    ("Цветная подсветка", "Color glow"),
    ("Живой остров", "Live island"),
    ("Камера и микрофон", "Camera and mic"),
    ("Прятать в полноэкранном", "Hide in full screen"),
    ("Раскрываться при событиях", "Expand on events"),
    ("Уведомления программ", "App notifications"),
    ("чёлку можно и просто перетащить мышью — к краю или на другой экран", "you can also drag the notch with the mouse — to an edge or another screen"),
    ("выключенная вкладка не работает вовсе: без CI/CD чёлка не ходит в GitHub", "a disabled tab does nothing at all: without CI/CD the notch never calls GitHub"),
    ("GitHub и CI/CD", "GitHub and CI/CD"),
    ("GitHub выключен: чёлка его не опрашивает и токен не ищет.", "GitHub is off: the notch doesn't poll it or look for a token."),
    ("Включите, если пользуетесь GitHub Actions.", "Turn it on if you use GitHub Actions."),
    ("Организация", "Organization"),
    ("Проверять каждые", "Check every"),
    ("токен берётся из Git на этом компьютере и никуда не сохраняется", "the token comes from Git on this computer and is never stored"),
    ("подключены", "connected"),
    ("подключить", "connect"),
    ("Разрешать из чёлки", "Allow from the notch"),
    ("Ждать ответа", "Wait for an answer"),
    ("Модель чата", "Chat model"),
    (
        "«Разрешать из чёлки»: когда Claude Code спрашивает разрешение, в чёлке появятся кнопки «Разрешить» и «Отклонить». Не ответили за это время — спросит терминал, как обычно.",
        "“Allow from the notch”: when Claude Code asks for permission, the notch shows Allow and Deny. No answer in time — the terminal asks as usual.",
    ),
    ("хуки пишутся в ~/.claude/settings.json, рядом — копия прежнего файла", "hooks go to ~/.claude/settings.json, with a backup of the old file next to it"),
    ("Выключить микрофон", "Mute microphone"),
    ("нажмите сочетание…", "press a shortcut…"),
    ("щёлкните строку и нажмите новое сочетание", "click a row and press a new shortcut"),
    ("Esc — отмена", "Esc — cancel"),
    ("Backspace — выключить", "Backspace — off"),
    ("Запуск вместе с Windows", "Start with Windows"),
    ("Проверять обновления", "Check for updates"),
    ("История буфера обмена", "Clipboard history"),
    ("Не давать засыпать", "Keep the PC awake"),
    ("добавить", "add"),
    ("Календари (ICS)", "Calendars (ICS)"),
    ("Подождите…", "Please wait…"),
    ("Проверить обновления", "Check for updates"),
    ("Пройти мастер заново", "Run setup again"),
    ("Закрыть программу", "Quit CiNotch"),
    ("календари и свои плитки — в config.json: ключи calendars и widgets", "calendars and custom tiles live in config.json: keys calendars and widgets"),
    ("Репозитории", "Repositories"),
    ("сами, свежие", "auto, recent"),
    ("Привет! Это CiNotch", "Hi! This is CiNotch"),
    ("Три вопроса — и чёлка готова. Всё можно поменять потом в настройках.", "Three questions and the notch is ready. You can change everything later in settings."),
    ("Где поселить чёлку?", "Where should the notch live?"),
    ("Под камерой, в углу или сбоку экрана. Потом её можно просто перетащить.", "Under the camera, in a corner or on the side of the screen. You can drag it later."),
    ("Что показывать?", "What should it show?"),
    ("Выключенные вкладки не работают вовсе и ничего не опрашивают.", "Disabled tabs do nothing and poll nothing."),
    ("Для работы с кодом", "For coding"),
    ("GitHub CI/CD, сессии Claude Code, проверка сайтов, порты — и всё для всех", "GitHub CI/CD, Claude Code sessions, site checks, ports — plus everything below"),
    ("Для всех", "For everyone"),
    ("музыка, система, карман с файлами и задачами, живой остров. Без GitHub", "music, system, a pocket for files and tasks, the live island. No GitHub"),
    ("Назад", "Back"),
    ("Готово", "Done"),
    ("Дальше", "Next"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english() {
        set_en(true);
        assert_eq!(tr("Настройки"), "Settings");
        assert_eq!(tr("Порты · 3"), "Ports · 3");
        assert_eq!(tr("5 мин"), "5 min");
        assert_eq!(tr("пн 14:30"), "Mon 14:30");
        assert_eq!(tr("12 коммитов за год"), "12 commits this year");
        assert_eq!(tr("Серия сейчас 3 дня · самая длинная 12 дней"), "Current streak 3 days · longest 12 days");
        assert_eq!(tr("api просит: Bash"), "api asks: Bash");
        assert_eq!(tr("шаг 2 из 5"), "step 2 of 5");
        assert_eq!(tr("обновлено 5 мин назад"), "updated 5 min ago");
        assert_eq!(tr("Ctrl+Shift+Пробел"), "Ctrl+Shift+Space");
        assert_eq!(tr("24 ч 99% · 7 д 98% · 30 д 97%"), "24 h 99% · 7 d 98% · 30 d 97%");
        // User content stays as it is.
        assert_eq!(tr("Поправить отступы в шапке"), "Поправить отступы в шапке");
        assert_eq!(tr("Русский"), "Русский");
        assert!(tr("Установить CiNotch?\n\nПрограмма скопируется в вашу папку программ, появятся ярлыки на рабочем столе и в «Пуске», включится запуск вместе с Windows.\n\n«Нет» — просто запустить отсюда.").starts_with("Install"));
        assert_eq!(tr("‹ сверху по центру ›"), "‹ top center ›");
        assert_eq!(tr("Привет из Москвы"), "Привет из Москвы");
        assert_eq!(tr("упал: Тесты"), "failed: Тесты");
        assert_eq!(tr("отчёт.pdf и ещё 2"), "отчёт.pdf and 2 more");
        set_en(false);
        assert_eq!(tr("Настройки"), "Настройки");
    }
}

#[cfg(test)]
mod probe {
    /// `CINOTCH_LITS=<file> cargo test probe_lits -- --ignored --nocapture`: Russian literals with no English.
    #[test]
    #[ignore]
    fn probe_lits() {
        let Some(p) = std::env::var_os("CINOTCH_LITS") else { return };
        super::set_en(true);
        for l in std::fs::read_to_string(p).unwrap().lines() {
            if l.starts_with("## ") {
                continue;
            }
            let mut s = String::new();
            let mut rest = l;
            while let Some(i) = rest.find('{') {
                s.push_str(&rest[..i]);
                let j = rest[i..].find('}').map(|j| i + j + 1).unwrap_or(rest.len());
                s.push('7');
                rest = &rest[j..];
            }
            s.push_str(rest);
            let s = s.replace("\n", "\n");
            if super::tr(&s) == s {
                println!("MISS {l}");
            }
        }
    }
}
