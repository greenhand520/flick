//! Emoji 数据表（由 Unicode emoji-test.txt 生成，仅含基础码位，肤色/颜色变体由界面动态生成）。

/// Emoji 变体类型：决定该条目是否显示颜色/肤色下拉。

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum VarKind {
    None,
    Skin,
    Hearts,
    Circles,
    Squares,
    Diamonds,
    Triangles,
}

/// 单个 Emoji 条目。
pub struct EmojiDef {
    /// Emoji 字符。
    pub ch: &'static str,
    /// 英文名称（用于复制提示/无障碍）。
    pub name: &'static str,
    /// 变体类型。
    pub var: VarKind,
}

/// Emoji 分类：名称 + 条目。
pub static EMOJI_GROUPS: &[(&str, &[EmojiDef])] = &[
    (
        "黄脸",
        &[
            EmojiDef {
                ch: "😀",
                name: "grinning face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😃",
                name: "grinning face with big eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😄",
                name: "grinning face with smiling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😁",
                name: "beaming face with smiling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😆",
                name: "grinning squinting face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😅",
                name: "grinning face with sweat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤣",
                name: "rolling on the floor laughing",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😂",
                name: "face with tears of joy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙂",
                name: "slightly smiling face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙃",
                name: "upside-down face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫠",
                name: "melting face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫫",
                name: "cracking face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😉",
                name: "winking face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😊",
                name: "smiling face with smiling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😇",
                name: "smiling face with halo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥰",
                name: "smiling face with hearts",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😍",
                name: "smiling face with heart-eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤩",
                name: "star-struck",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😘",
                name: "face blowing a kiss",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😗",
                name: "kissing face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☺️",
                name: "smiling face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😚",
                name: "kissing face with closed eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😙",
                name: "kissing face with smiling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥲",
                name: "smiling face with tear",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😋",
                name: "face savoring food",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😛",
                name: "face with tongue",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😜",
                name: "winking face with tongue",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤪",
                name: "zany face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😝",
                name: "squinting face with tongue",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤑",
                name: "money-mouth face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤗",
                name: "smiling face with open hands",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤭",
                name: "face with hand over mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫢",
                name: "face with open eyes and hand over mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫣",
                name: "face with peeking eye",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤫",
                name: "shushing face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤔",
                name: "thinking face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫡",
                name: "saluting face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤐",
                name: "zipper-mouth face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤨",
                name: "face with raised eyebrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😐",
                name: "neutral face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😑",
                name: "expressionless face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😶",
                name: "face without mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫥",
                name: "dotted line face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😏",
                name: "smirking face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😒",
                name: "unamused face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙄",
                name: "face with rolling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😬",
                name: "grimacing face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤥",
                name: "lying face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫨",
                name: "shaking face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😌",
                name: "relieved face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😔",
                name: "pensive face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😪",
                name: "sleepy face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤤",
                name: "drooling face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😴",
                name: "sleeping face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫩",
                name: "face with bags under eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😷",
                name: "face with medical mask",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤒",
                name: "face with thermometer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤕",
                name: "face with head-bandage",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤢",
                name: "nauseated face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤮",
                name: "face vomiting",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤧",
                name: "sneezing face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥵",
                name: "hot face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥶",
                name: "cold face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥴",
                name: "woozy face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😵",
                name: "face with crossed-out eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤯",
                name: "exploding head",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤠",
                name: "cowboy hat face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥳",
                name: "partying face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥸",
                name: "disguised face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😎",
                name: "smiling face with sunglasses",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤓",
                name: "nerd face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧐",
                name: "face with monocle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😕",
                name: "confused face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫤",
                name: "face with diagonal mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😟",
                name: "worried face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙁",
                name: "slightly frowning face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☹️",
                name: "frowning face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😮",
                name: "face with open mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😯",
                name: "hushed face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😲",
                name: "astonished face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😳",
                name: "flushed face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫪",
                name: "distorted face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥺",
                name: "pleading face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥹",
                name: "face holding back tears",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😦",
                name: "frowning face with open mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😧",
                name: "anguished face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😨",
                name: "fearful face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😰",
                name: "anxious face with sweat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😥",
                name: "sad but relieved face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😢",
                name: "crying face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😭",
                name: "loudly crying face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😱",
                name: "face screaming in fear",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😖",
                name: "confounded face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😣",
                name: "persevering face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😞",
                name: "disappointed face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😓",
                name: "downcast face with sweat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😩",
                name: "weary face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😫",
                name: "tired face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥱",
                name: "yawning face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😤",
                name: "face with steam from nose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😡",
                name: "enraged face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😠",
                name: "angry face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤬",
                name: "face with symbols on mouth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😈",
                name: "smiling face with horns",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👿",
                name: "angry face with horns",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💀",
                name: "skull",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☠️",
                name: "skull and crossbones",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💩",
                name: "pile of poo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤡",
                name: "clown face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👹",
                name: "ogre",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👺",
                name: "goblin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👻",
                name: "ghost",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👽",
                name: "alien",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👾",
                name: "alien monster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤖",
                name: "robot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😺",
                name: "grinning cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😸",
                name: "grinning cat with smiling eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😹",
                name: "cat with tears of joy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😻",
                name: "smiling cat with heart-eyes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😼",
                name: "cat with wry smile",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😽",
                name: "kissing cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙀",
                name: "weary cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😿",
                name: "crying cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "😾",
                name: "pouting cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙈",
                name: "see-no-evil monkey",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙉",
                name: "hear-no-evil monkey",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🙊",
                name: "speak-no-evil monkey",
                var: VarKind::None,
            },
        ],
    ),
    (
        "动物",
        &[
            EmojiDef {
                ch: "🐵",
                name: "monkey face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐒",
                name: "monkey",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦍",
                name: "gorilla",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦧",
                name: "orangutan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐶",
                name: "dog face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐕",
                name: "dog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦮",
                name: "guide dog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐩",
                name: "poodle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐺",
                name: "wolf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦊",
                name: "fox",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦝",
                name: "raccoon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐱",
                name: "cat face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐈",
                name: "cat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦁",
                name: "lion",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐯",
                name: "tiger face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐅",
                name: "tiger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐆",
                name: "leopard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐴",
                name: "horse face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫎",
                name: "moose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫏",
                name: "donkey",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐎",
                name: "horse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦄",
                name: "unicorn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦓",
                name: "zebra",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦌",
                name: "deer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦬",
                name: "bison",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐮",
                name: "cow face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐂",
                name: "ox",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐃",
                name: "water buffalo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐄",
                name: "cow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐷",
                name: "pig face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐖",
                name: "pig",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐗",
                name: "boar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐽",
                name: "pig nose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐏",
                name: "ram",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐑",
                name: "ewe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐐",
                name: "goat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐪",
                name: "camel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐫",
                name: "two-hump camel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦙",
                name: "llama",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦒",
                name: "giraffe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐘",
                name: "elephant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦣",
                name: "mammoth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦏",
                name: "rhinoceros",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦛",
                name: "hippopotamus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐭",
                name: "mouse face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐁",
                name: "mouse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐀",
                name: "rat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐹",
                name: "hamster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐰",
                name: "rabbit face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐇",
                name: "rabbit",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐿️",
                name: "chipmunk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦫",
                name: "beaver",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦔",
                name: "hedgehog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦇",
                name: "bat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐻",
                name: "bear",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐨",
                name: "koala",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐼",
                name: "panda",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦥",
                name: "sloth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦦",
                name: "otter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦨",
                name: "skunk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦘",
                name: "kangaroo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦡",
                name: "badger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐾",
                name: "paw prints",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦃",
                name: "turkey",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐔",
                name: "chicken",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐓",
                name: "rooster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐣",
                name: "hatching chick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐤",
                name: "baby chick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐥",
                name: "front-facing baby chick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐦",
                name: "bird",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐧",
                name: "penguin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕊️",
                name: "dove",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦅",
                name: "eagle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦆",
                name: "duck",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦢",
                name: "swan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦉",
                name: "owl",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦤",
                name: "dodo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪶",
                name: "feather",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦩",
                name: "flamingo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦚",
                name: "peacock",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦜",
                name: "parrot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪽",
                name: "wing",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪿",
                name: "goose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐸",
                name: "frog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐊",
                name: "crocodile",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐢",
                name: "turtle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦎",
                name: "lizard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐍",
                name: "snake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐲",
                name: "dragon face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐉",
                name: "dragon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦕",
                name: "sauropod",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦖",
                name: "T-Rex",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐳",
                name: "spouting whale",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐋",
                name: "whale",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐬",
                name: "dolphin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫍",
                name: "orca",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦭",
                name: "seal",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐟",
                name: "fish",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐠",
                name: "tropical fish",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐡",
                name: "blowfish",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦈",
                name: "shark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐙",
                name: "octopus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐚",
                name: "spiral shell",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪸",
                name: "coral",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪼",
                name: "jellyfish",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦀",
                name: "crab",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦞",
                name: "lobster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦐",
                name: "shrimp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦑",
                name: "squid",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦪",
                name: "oyster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐌",
                name: "snail",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦋",
                name: "butterfly",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫌",
                name: "monarch butterfly",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐛",
                name: "bug",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐜",
                name: "ant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐝",
                name: "honeybee",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪲",
                name: "beetle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🐞",
                name: "lady beetle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦗",
                name: "cricket",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪳",
                name: "cockroach",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕷️",
                name: "spider",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕸️",
                name: "spider web",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦂",
                name: "scorpion",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦟",
                name: "mosquito",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪰",
                name: "fly",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪱",
                name: "worm",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦠",
                name: "microbe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💐",
                name: "bouquet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌸",
                name: "cherry blossom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💮",
                name: "white flower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪷",
                name: "lotus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏵️",
                name: "rosette",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌹",
                name: "rose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥀",
                name: "wilted flower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌺",
                name: "hibiscus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌻",
                name: "sunflower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌼",
                name: "blossom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌷",
                name: "tulip",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪻",
                name: "hyacinth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌱",
                name: "seedling",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪴",
                name: "potted plant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌲",
                name: "evergreen tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌳",
                name: "deciduous tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌴",
                name: "palm tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌵",
                name: "cactus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌾",
                name: "sheaf of rice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌿",
                name: "herb",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☘️",
                name: "shamrock",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍀",
                name: "four leaf clover",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍁",
                name: "maple leaf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍂",
                name: "fallen leaf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍃",
                name: "leaf fluttering in wind",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪹",
                name: "empty nest",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪺",
                name: "nest with eggs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍄",
                name: "mushroom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪾",
                name: "leafless tree",
                var: VarKind::None,
            },
        ],
    ),
    (
        "食物",
        &[
            EmojiDef {
                ch: "🍇",
                name: "grapes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍈",
                name: "melon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍉",
                name: "watermelon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍊",
                name: "tangerine",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍋",
                name: "lemon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍌",
                name: "banana",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍍",
                name: "pineapple",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥭",
                name: "mango",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍎",
                name: "red apple",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍏",
                name: "green apple",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍐",
                name: "pear",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍑",
                name: "peach",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍒",
                name: "cherries",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍓",
                name: "strawberry",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫐",
                name: "blueberries",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥝",
                name: "kiwi fruit",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍅",
                name: "tomato",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫒",
                name: "olive",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥥",
                name: "coconut",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥑",
                name: "avocado",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍆",
                name: "eggplant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥔",
                name: "potato",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥕",
                name: "carrot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌽",
                name: "ear of corn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌶️",
                name: "hot pepper",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫑",
                name: "bell pepper",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥒",
                name: "cucumber",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫝",
                name: "pickle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥬",
                name: "leafy green",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥦",
                name: "broccoli",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧄",
                name: "garlic",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧅",
                name: "onion",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥜",
                name: "peanuts",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫘",
                name: "beans",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌰",
                name: "chestnut",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫚",
                name: "ginger root",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫛",
                name: "pea pod",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫜",
                name: "root vegetable",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍞",
                name: "bread",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥐",
                name: "croissant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥖",
                name: "baguette bread",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫓",
                name: "flatbread",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥨",
                name: "pretzel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥯",
                name: "bagel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥞",
                name: "pancakes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧇",
                name: "waffle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧀",
                name: "cheese wedge",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍖",
                name: "meat on bone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍗",
                name: "poultry leg",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥩",
                name: "cut of meat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥓",
                name: "bacon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍔",
                name: "hamburger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍟",
                name: "french fries",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍕",
                name: "pizza",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌭",
                name: "hot dog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥪",
                name: "sandwich",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌮",
                name: "taco",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌯",
                name: "burrito",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫔",
                name: "tamale",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥙",
                name: "stuffed flatbread",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧆",
                name: "falafel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥚",
                name: "egg",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍳",
                name: "cooking",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥘",
                name: "shallow pan of food",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍲",
                name: "pot of food",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫕",
                name: "fondue",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥣",
                name: "bowl with spoon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥗",
                name: "green salad",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍿",
                name: "popcorn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧈",
                name: "butter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧂",
                name: "salt",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥫",
                name: "canned food",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍱",
                name: "bento box",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍘",
                name: "rice cracker",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍙",
                name: "rice ball",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍚",
                name: "cooked rice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍛",
                name: "curry rice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍜",
                name: "steaming bowl",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍝",
                name: "spaghetti",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍠",
                name: "roasted sweet potato",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍢",
                name: "oden",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍣",
                name: "sushi",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍤",
                name: "fried shrimp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍥",
                name: "fish cake with swirl",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥮",
                name: "moon cake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍡",
                name: "dango",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥟",
                name: "dumpling",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥠",
                name: "fortune cookie",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥡",
                name: "takeout box",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍦",
                name: "soft ice cream",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍧",
                name: "shaved ice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍨",
                name: "ice cream",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍩",
                name: "doughnut",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍪",
                name: "cookie",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎂",
                name: "birthday cake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍰",
                name: "shortcake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧁",
                name: "cupcake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥧",
                name: "pie",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍫",
                name: "chocolate bar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍬",
                name: "candy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍭",
                name: "lollipop",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍮",
                name: "custard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍯",
                name: "honey pot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍼",
                name: "baby bottle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥛",
                name: "glass of milk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☕",
                name: "hot beverage",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫖",
                name: "teapot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍵",
                name: "teacup without handle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍶",
                name: "sake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍾",
                name: "bottle with popping cork",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍷",
                name: "wine glass",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍸",
                name: "cocktail glass",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍹",
                name: "tropical drink",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍺",
                name: "beer mug",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍻",
                name: "clinking beer mugs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥂",
                name: "clinking glasses",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥃",
                name: "tumbler glass",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫗",
                name: "pouring liquid",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥤",
                name: "cup with straw",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧋",
                name: "bubble tea",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧃",
                name: "beverage box",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧉",
                name: "mate",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧊",
                name: "ice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥢",
                name: "chopsticks",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍽️",
                name: "fork and knife with plate",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍴",
                name: "fork and knife",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥄",
                name: "spoon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔪",
                name: "kitchen knife",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫙",
                name: "jar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏺",
                name: "amphora",
                var: VarKind::None,
            },
        ],
    ),
    (
        "手势",
        &[
            EmojiDef {
                ch: "👋",
                name: "waving hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤚",
                name: "raised back of hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🖐️",
                name: "hand with fingers splayed",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "✋",
                name: "raised hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🖖",
                name: "vulcan salute",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫱",
                name: "rightwards hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫲",
                name: "leftwards hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫳",
                name: "palm down hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫴",
                name: "palm up hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫷",
                name: "leftwards pushing hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫸",
                name: "rightwards pushing hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👌",
                name: "OK hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤌",
                name: "pinched fingers",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤏",
                name: "pinching hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "✌️",
                name: "victory hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤞",
                name: "crossed fingers",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫰",
                name: "hand with index finger and thumb crossed",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤟",
                name: "love-you gesture",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤘",
                name: "sign of the horns",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤙",
                name: "call me hand",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👈",
                name: "backhand index pointing left",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👉",
                name: "backhand index pointing right",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👆",
                name: "backhand index pointing up",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🖕",
                name: "middle finger",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👇",
                name: "backhand index pointing down",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "☝️",
                name: "index pointing up",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫵",
                name: "index pointing at the viewer",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👍",
                name: "thumbs up",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👎",
                name: "thumbs down",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫹",
                name: "leftwards thumb sign",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫺",
                name: "rightwards thumb sign",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "✊",
                name: "raised fist",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👊",
                name: "oncoming fist",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤛",
                name: "left-facing fist",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤜",
                name: "right-facing fist",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👏",
                name: "clapping hands",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🙌",
                name: "raising hands",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🫶",
                name: "heart hands",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "👐",
                name: "open hands",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤲",
                name: "palms up together",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🤝",
                name: "handshake",
                var: VarKind::Skin,
            },
            EmojiDef {
                ch: "🙏",
                name: "folded hands",
                var: VarKind::Skin,
            },
        ],
    ),
    (
        "心形",
        &[
            EmojiDef {
                ch: "💌",
                name: "love letter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💘",
                name: "heart with arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💝",
                name: "heart with ribbon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💖",
                name: "sparkling heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💗",
                name: "growing heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💓",
                name: "beating heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💞",
                name: "revolving hearts",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💕",
                name: "two hearts",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💟",
                name: "heart decoration",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❣️",
                name: "heart exclamation",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💔",
                name: "broken heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❤️",
                name: "red heart",
                var: VarKind::Hearts,
            },
            EmojiDef {
                ch: "🩷",
                name: "pink heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧡",
                name: "orange heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💛",
                name: "yellow heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💚",
                name: "green heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💙",
                name: "blue heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩵",
                name: "light blue heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💜",
                name: "purple heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤎",
                name: "brown heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖤",
                name: "black heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩶",
                name: "grey heart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🤍",
                name: "white heart",
                var: VarKind::None,
            },
        ],
    ),
    (
        "交通",
        &[
            EmojiDef {
                ch: "🚂",
                name: "locomotive",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚃",
                name: "railway car",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚄",
                name: "high-speed train",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚅",
                name: "bullet train",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚆",
                name: "train",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚇",
                name: "metro",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚈",
                name: "light rail",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚉",
                name: "station",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚊",
                name: "tram",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚝",
                name: "monorail",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚞",
                name: "mountain railway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚋",
                name: "tram car",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚌",
                name: "bus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚍",
                name: "oncoming bus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚎",
                name: "trolleybus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚐",
                name: "minibus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚑",
                name: "ambulance",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚒",
                name: "fire engine",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚓",
                name: "police car",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚔",
                name: "oncoming police car",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚕",
                name: "taxi",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚖",
                name: "oncoming taxi",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚗",
                name: "automobile",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚘",
                name: "oncoming automobile",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚙",
                name: "sport utility vehicle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛻",
                name: "pickup truck",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚚",
                name: "delivery truck",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚛",
                name: "articulated lorry",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚜",
                name: "tractor",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏎️",
                name: "racing car",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏍️",
                name: "motorcycle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛵",
                name: "motor scooter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦽",
                name: "manual wheelchair",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦼",
                name: "motorized wheelchair",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛺",
                name: "auto rickshaw",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚲",
                name: "bicycle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛴",
                name: "kick scooter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛹",
                name: "skateboard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛼",
                name: "roller skate",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚏",
                name: "bus stop",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛣️",
                name: "motorway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛤️",
                name: "railway track",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛢️",
                name: "oil drum",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛽",
                name: "fuel pump",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛞",
                name: "wheel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚨",
                name: "police car light",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚥",
                name: "horizontal traffic light",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚦",
                name: "vertical traffic light",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛑",
                name: "stop sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚧",
                name: "construction",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛙",
                name: "lighthouse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚓",
                name: "anchor",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛟",
                name: "ring buoy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛵",
                name: "sailboat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛶",
                name: "canoe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚤",
                name: "speedboat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛳️",
                name: "passenger ship",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛴️",
                name: "ferry",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛥️",
                name: "motor boat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚢",
                name: "ship",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✈️",
                name: "airplane",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛩️",
                name: "small airplane",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛫",
                name: "airplane departure",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛬",
                name: "airplane arrival",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪂",
                name: "parachute",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💺",
                name: "seat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚁",
                name: "helicopter",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚟",
                name: "suspension railway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚠",
                name: "mountain cableway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚡",
                name: "aerial tramway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛰️",
                name: "satellite",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚀",
                name: "rocket",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛸",
                name: "flying saucer",
                var: VarKind::None,
            },
        ],
    ),
    (
        "标志",
        &[
            EmojiDef {
                ch: "🏧",
                name: "ATM sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚮",
                name: "litter in bin sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚰",
                name: "potable water",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♿",
                name: "wheelchair symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚹",
                name: "men’s room",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚺",
                name: "women’s room",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚻",
                name: "restroom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚼",
                name: "baby symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚾",
                name: "water closet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛂",
                name: "passport control",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛃",
                name: "customs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛄",
                name: "baggage claim",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛅",
                name: "left luggage",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚠️",
                name: "warning",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚸",
                name: "children crossing",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛔",
                name: "no entry",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚫",
                name: "prohibited",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚳",
                name: "no bicycles",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚭",
                name: "no smoking",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚯",
                name: "no littering",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚱",
                name: "non-potable water",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚷",
                name: "no pedestrians",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📵",
                name: "no mobile phones",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔞",
                name: "no one under eighteen",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☢️",
                name: "radioactive",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☣️",
                name: "biohazard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⬆️",
                name: "up arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↗️",
                name: "up-right arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➡️",
                name: "right arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↘️",
                name: "down-right arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⬇️",
                name: "down arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↙️",
                name: "down-left arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⬅️",
                name: "left arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↖️",
                name: "up-left arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↕️",
                name: "up-down arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↔️",
                name: "left-right arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↩️",
                name: "right arrow curving left",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "↪️",
                name: "left arrow curving right",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⤴️",
                name: "right arrow curving up",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⤵️",
                name: "right arrow curving down",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔃",
                name: "clockwise vertical arrows",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔄",
                name: "counterclockwise arrows button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔙",
                name: "BACK arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔚",
                name: "END arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔛",
                name: "ON! arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔜",
                name: "SOON arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔝",
                name: "TOP arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛐",
                name: "place of worship",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚛️",
                name: "atom symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕉️",
                name: "om",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✡️",
                name: "star of David",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☸️",
                name: "wheel of dharma",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☯️",
                name: "yin yang",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✝️",
                name: "latin cross",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☦️",
                name: "orthodox cross",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☪️",
                name: "star and crescent",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☮️",
                name: "peace symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕎",
                name: "menorah",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔯",
                name: "dotted six-pointed star",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪯",
                name: "khanda",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚕️",
                name: "medical symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♻️",
                name: "recycling symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚜️",
                name: "fleur-de-lis",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔱",
                name: "trident emblem",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📛",
                name: "name badge",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔰",
                name: "Japanese symbol for beginner",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⭕",
                name: "hollow red circle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✅",
                name: "check mark button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☑️",
                name: "check box with check",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✔️",
                name: "check mark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❌",
                name: "cross mark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❎",
                name: "cross mark button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➰",
                name: "curly loop",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➿",
                name: "double curly loop",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "〽️",
                name: "part alternation mark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✳️",
                name: "eight-spoked asterisk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✴️",
                name: "eight-pointed star",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❇️",
                name: "sparkle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "©️",
                name: "copyright",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "®️",
                name: "registered",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "™️",
                name: "trade mark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫟",
                name: "splatter",
                var: VarKind::None,
            },
        ],
    ),
    (
        "元素",
        &[
            EmojiDef {
                ch: "♈",
                name: "Aries",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♉",
                name: "Taurus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♊",
                name: "Gemini",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♋",
                name: "Cancer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♌",
                name: "Leo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♍",
                name: "Virgo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♎",
                name: "Libra",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♏",
                name: "Scorpio",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♐",
                name: "Sagittarius",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♑",
                name: "Capricorn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♒",
                name: "Aquarius",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♓",
                name: "Pisces",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛎",
                name: "Ophiuchus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔀",
                name: "shuffle tracks button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔁",
                name: "repeat button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔂",
                name: "repeat single button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "▶️",
                name: "play button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏩",
                name: "fast-forward button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏭️",
                name: "next track button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏯️",
                name: "play or pause button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "◀️",
                name: "reverse button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏪",
                name: "fast reverse button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏮️",
                name: "last track button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔼",
                name: "upwards button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏫",
                name: "fast up button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔽",
                name: "downwards button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏬",
                name: "fast down button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏸️",
                name: "pause button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏹️",
                name: "stop button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏺️",
                name: "record button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⏏️",
                name: "eject button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎦",
                name: "cinema",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔅",
                name: "dim button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔆",
                name: "bright button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📶",
                name: "antenna bars",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛜",
                name: "wireless",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📳",
                name: "vibration mode",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📴",
                name: "mobile phone off",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♀️",
                name: "female sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♂️",
                name: "male sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚧️",
                name: "transgender symbol",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✖️",
                name: "multiply",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➕",
                name: "plus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➖",
                name: "minus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "➗",
                name: "divide",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🟰",
                name: "heavy equals sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♾️",
                name: "infinity",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💱",
                name: "currency exchange",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💲",
                name: "heavy dollar sign",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔴",
                name: "red circle",
                var: VarKind::Circles,
            },
            EmojiDef {
                ch: "🟥",
                name: "red square",
                var: VarKind::Squares,
            },
            EmojiDef {
                ch: "◼️",
                name: "black medium square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "◻️",
                name: "white medium square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "◾",
                name: "black medium-small square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "◽",
                name: "white medium-small square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "▪️",
                name: "black small square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "▫️",
                name: "white small square",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔶",
                name: "large orange diamond",
                var: VarKind::Diamonds,
            },
            EmojiDef {
                ch: "🔺",
                name: "red triangle pointed up",
                var: VarKind::Triangles,
            },
            EmojiDef {
                ch: "💠",
                name: "diamond with a dot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔘",
                name: "radio button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔳",
                name: "white square button",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔲",
                name: "black square button",
                var: VarKind::None,
            },
        ],
    ),
    (
        "风景",
        &[
            EmojiDef {
                ch: "💐",
                name: "bouquet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌸",
                name: "cherry blossom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💮",
                name: "white flower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪷",
                name: "lotus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏵️",
                name: "rosette",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌹",
                name: "rose",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥀",
                name: "wilted flower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌺",
                name: "hibiscus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌻",
                name: "sunflower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌼",
                name: "blossom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌷",
                name: "tulip",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪻",
                name: "hyacinth",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌱",
                name: "seedling",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪴",
                name: "potted plant",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌲",
                name: "evergreen tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌳",
                name: "deciduous tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌴",
                name: "palm tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌵",
                name: "cactus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌾",
                name: "sheaf of rice",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌿",
                name: "herb",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☘️",
                name: "shamrock",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍀",
                name: "four leaf clover",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍁",
                name: "maple leaf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍂",
                name: "fallen leaf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍃",
                name: "leaf fluttering in wind",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪹",
                name: "empty nest",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪺",
                name: "nest with eggs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🍄",
                name: "mushroom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪾",
                name: "leafless tree",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏔️",
                name: "snow-capped mountain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛰️",
                name: "mountain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛘",
                name: "landslide",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌋",
                name: "volcano",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗻",
                name: "mount fuji",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏕️",
                name: "camping",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏖️",
                name: "beach with umbrella",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏜️",
                name: "desert",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏝️",
                name: "desert island",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏞️",
                name: "national park",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏟️",
                name: "stadium",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏛️",
                name: "classical building",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏗️",
                name: "building construction",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧱",
                name: "brick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪨",
                name: "rock",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪵",
                name: "wood",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛖",
                name: "hut",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏘️",
                name: "houses",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏚️",
                name: "derelict house",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏠",
                name: "house",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏡",
                name: "house with garden",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏢",
                name: "office building",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏣",
                name: "Japanese post office",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏤",
                name: "post office",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏥",
                name: "hospital",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏦",
                name: "bank",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏨",
                name: "hotel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏩",
                name: "love hotel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏪",
                name: "convenience store",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏫",
                name: "school",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏬",
                name: "department store",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏭",
                name: "factory",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏯",
                name: "Japanese castle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏰",
                name: "castle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💒",
                name: "wedding",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗼",
                name: "Tokyo tower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗽",
                name: "Statue of Liberty",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛲",
                name: "fountain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛺",
                name: "tent",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌁",
                name: "foggy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌃",
                name: "night with stars",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏙️",
                name: "cityscape",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌄",
                name: "sunrise over mountains",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌅",
                name: "sunrise",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌆",
                name: "cityscape at dusk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌇",
                name: "sunset",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌉",
                name: "bridge at night",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "♨️",
                name: "hot springs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎠",
                name: "carousel horse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛝",
                name: "playground slide",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎡",
                name: "ferris wheel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎢",
                name: "roller coaster",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💈",
                name: "barber pole",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎪",
                name: "circus tent",
                var: VarKind::None,
            },
        ],
    ),
    (
        "天气",
        &[
            EmojiDef {
                ch: "🌑",
                name: "new moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌒",
                name: "waxing crescent moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌓",
                name: "first quarter moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌔",
                name: "waxing gibbous moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌕",
                name: "full moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌖",
                name: "waning gibbous moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌗",
                name: "last quarter moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌘",
                name: "waning crescent moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌙",
                name: "crescent moon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌚",
                name: "new moon face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌛",
                name: "first quarter moon face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌜",
                name: "last quarter moon face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌡️",
                name: "thermometer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☀️",
                name: "sun",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌝",
                name: "full moon face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌞",
                name: "sun with face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪐",
                name: "ringed planet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⭐",
                name: "star",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌟",
                name: "glowing star",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌠",
                name: "shooting star",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌌",
                name: "milky way",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☁️",
                name: "cloud",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛅",
                name: "sun behind cloud",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛈️",
                name: "cloud with lightning and rain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌤️",
                name: "sun behind small cloud",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌥️",
                name: "sun behind large cloud",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌦️",
                name: "sun behind rain cloud",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌧️",
                name: "cloud with rain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌨️",
                name: "cloud with snow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌩️",
                name: "cloud with lightning",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌪️",
                name: "tornado",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌫️",
                name: "fog",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌬️",
                name: "wind face",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌀",
                name: "cyclone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌈",
                name: "rainbow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌂",
                name: "closed umbrella",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☂️",
                name: "umbrella",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☔",
                name: "umbrella with rain drops",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛱️",
                name: "umbrella on ground",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚡",
                name: "high voltage",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "❄️",
                name: "snowflake",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☃️",
                name: "snowman",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛄",
                name: "snowman without snow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☄️",
                name: "comet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪋",
                name: "meteor",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔥",
                name: "fire",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💧",
                name: "droplet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🌊",
                name: "water wave",
                var: VarKind::None,
            },
        ],
    ),
    (
        "物品",
        &[
            EmojiDef {
                ch: "👓",
                name: "glasses",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕶️",
                name: "sunglasses",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥽",
                name: "goggles",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥼",
                name: "lab coat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦺",
                name: "safety vest",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👔",
                name: "necktie",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👕",
                name: "t-shirt",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👖",
                name: "jeans",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧣",
                name: "scarf",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧤",
                name: "gloves",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧥",
                name: "coat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧦",
                name: "socks",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👗",
                name: "dress",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👘",
                name: "kimono",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥻",
                name: "sari",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩱",
                name: "one-piece swimsuit",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩲",
                name: "briefs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩳",
                name: "shorts",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👙",
                name: "bikini",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👚",
                name: "woman’s clothes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪭",
                name: "folding hand fan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👛",
                name: "purse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👜",
                name: "handbag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👝",
                name: "clutch bag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛍️",
                name: "shopping bags",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎒",
                name: "backpack",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩴",
                name: "thong sandal",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👞",
                name: "man’s shoe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👟",
                name: "running shoe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥾",
                name: "hiking boot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥿",
                name: "flat shoe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👠",
                name: "high-heeled shoe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👡",
                name: "woman’s sandal",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩰",
                name: "ballet shoes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👢",
                name: "woman’s boot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪮",
                name: "hair pick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👑",
                name: "crown",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "👒",
                name: "woman’s hat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎩",
                name: "top hat",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎓",
                name: "graduation cap",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧢",
                name: "billed cap",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪖",
                name: "military helmet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛑️",
                name: "rescue worker’s helmet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📿",
                name: "prayer beads",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💄",
                name: "lipstick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💍",
                name: "ring",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💎",
                name: "gem stone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔇",
                name: "muted speaker",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔈",
                name: "speaker low volume",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔉",
                name: "speaker medium volume",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔊",
                name: "speaker high volume",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📢",
                name: "loudspeaker",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📣",
                name: "megaphone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📯",
                name: "postal horn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔔",
                name: "bell",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔕",
                name: "bell with slash",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎼",
                name: "musical score",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎵",
                name: "musical note",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎶",
                name: "musical notes",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎙️",
                name: "studio microphone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎚️",
                name: "level slider",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎛️",
                name: "control knobs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎤",
                name: "microphone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎧",
                name: "headphone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📻",
                name: "radio",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎷",
                name: "saxophone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎺",
                name: "trumpet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪊",
                name: "trombone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪗",
                name: "accordion",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎸",
                name: "guitar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎹",
                name: "musical keyboard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎻",
                name: "violin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪕",
                name: "banjo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🥁",
                name: "drum",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪘",
                name: "long drum",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪇",
                name: "maracas",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪈",
                name: "flute",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪉",
                name: "harp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📱",
                name: "mobile phone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📲",
                name: "mobile phone with arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "☎️",
                name: "telephone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📞",
                name: "telephone receiver",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📟",
                name: "pager",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📠",
                name: "fax machine",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔋",
                name: "battery",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪫",
                name: "low battery",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔌",
                name: "electric plug",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💻",
                name: "laptop",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖥️",
                name: "desktop computer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖨️",
                name: "printer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⌨️",
                name: "keyboard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖱️",
                name: "computer mouse",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖲️",
                name: "trackball",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💽",
                name: "computer disk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💾",
                name: "floppy disk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💿",
                name: "optical disk",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📀",
                name: "dvd",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧮",
                name: "abacus",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎥",
                name: "movie camera",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎞️",
                name: "film frames",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📽️",
                name: "film projector",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🎬",
                name: "clapper board",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📺",
                name: "television",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📷",
                name: "camera",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📸",
                name: "camera with flash",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📹",
                name: "video camera",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📼",
                name: "videocassette",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔍",
                name: "magnifying glass tilted left",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔎",
                name: "magnifying glass tilted right",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🕯️",
                name: "candle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💡",
                name: "light bulb",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔦",
                name: "flashlight",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏮",
                name: "red paper lantern",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪔",
                name: "diya lamp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📔",
                name: "notebook with decorative cover",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📕",
                name: "closed book",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📖",
                name: "open book",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📗",
                name: "green book",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📘",
                name: "blue book",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📙",
                name: "orange book",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📚",
                name: "books",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📓",
                name: "notebook",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📒",
                name: "ledger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📃",
                name: "page with curl",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📜",
                name: "scroll",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📄",
                name: "page facing up",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📰",
                name: "newspaper",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗞️",
                name: "rolled-up newspaper",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📑",
                name: "bookmark tabs",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔖",
                name: "bookmark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏷️",
                name: "label",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪙",
                name: "coin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💰",
                name: "money bag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪎",
                name: "treasure chest",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💴",
                name: "yen banknote",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💵",
                name: "dollar banknote",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💶",
                name: "euro banknote",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💷",
                name: "pound banknote",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💸",
                name: "money with wings",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💳",
                name: "credit card",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧾",
                name: "receipt",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💹",
                name: "chart increasing with yen",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✉️",
                name: "envelope",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📧",
                name: "e-mail",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📨",
                name: "incoming envelope",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📩",
                name: "envelope with arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📤",
                name: "outbox tray",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📥",
                name: "inbox tray",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📦",
                name: "package",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📫",
                name: "closed mailbox with raised flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📪",
                name: "closed mailbox with lowered flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📬",
                name: "open mailbox with raised flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📭",
                name: "open mailbox with lowered flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📮",
                name: "postbox",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗳️",
                name: "ballot box with ballot",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✏️",
                name: "pencil",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✒️",
                name: "black nib",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖋️",
                name: "fountain pen",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖊️",
                name: "pen",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖌️",
                name: "paintbrush",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖍️",
                name: "crayon",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📝",
                name: "memo",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪌",
                name: "eraser",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💼",
                name: "briefcase",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📁",
                name: "file folder",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📂",
                name: "open file folder",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗂️",
                name: "card index dividers",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📅",
                name: "calendar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📆",
                name: "tear-off calendar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗒️",
                name: "spiral notepad",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗓️",
                name: "spiral calendar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📇",
                name: "card index",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📈",
                name: "chart increasing",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📉",
                name: "chart decreasing",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📊",
                name: "bar chart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📋",
                name: "clipboard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📌",
                name: "pushpin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📍",
                name: "round pushpin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📎",
                name: "paperclip",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🖇️",
                name: "linked paperclips",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📏",
                name: "straight ruler",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📐",
                name: "triangular ruler",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "✂️",
                name: "scissors",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗃️",
                name: "card file box",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗄️",
                name: "file cabinet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗑️",
                name: "wastebasket",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔒",
                name: "locked",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔓",
                name: "unlocked",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔏",
                name: "locked with pen",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔐",
                name: "locked with key",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔑",
                name: "key",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗝️",
                name: "old key",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪍",
                name: "net with handle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔨",
                name: "hammer",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪓",
                name: "axe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛏️",
                name: "pick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚒️",
                name: "hammer and pick",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛠️",
                name: "hammer and wrench",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗡️",
                name: "dagger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚔️",
                name: "crossed swords",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💣",
                name: "bomb",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪃",
                name: "boomerang",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏹",
                name: "bow and arrow",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛡️",
                name: "shield",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪚",
                name: "carpentry saw",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔧",
                name: "wrench",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪛",
                name: "screwdriver",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔩",
                name: "nut and bolt",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚙️",
                name: "gear",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗜️",
                name: "clamp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚖️",
                name: "balance scale",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🦯",
                name: "white cane",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔗",
                name: "link",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⛓️",
                name: "chains",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪝",
                name: "hook",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧰",
                name: "toolbox",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧲",
                name: "magnet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪜",
                name: "ladder",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪏",
                name: "shovel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚗️",
                name: "alembic",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧪",
                name: "test tube",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧫",
                name: "petri dish",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧬",
                name: "dna",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔬",
                name: "microscope",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🔭",
                name: "telescope",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "📡",
                name: "satellite antenna",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💉",
                name: "syringe",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩸",
                name: "drop of blood",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "💊",
                name: "pill",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩹",
                name: "adhesive bandage",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩼",
                name: "crutch",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩺",
                name: "stethoscope",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🩻",
                name: "x-ray",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚪",
                name: "door",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛗",
                name: "elevator",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪞",
                name: "mirror",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪟",
                name: "window",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛏️",
                name: "bed",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛋️",
                name: "couch and lamp",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪑",
                name: "chair",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚽",
                name: "toilet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪠",
                name: "plunger",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚿",
                name: "shower",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛁",
                name: "bathtub",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪤",
                name: "mouse trap",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪒",
                name: "razor",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧴",
                name: "lotion bottle",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧷",
                name: "safety pin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧹",
                name: "broom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧺",
                name: "basket",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧻",
                name: "roll of paper",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪣",
                name: "bucket",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧼",
                name: "soap",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🫧",
                name: "bubbles",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪥",
                name: "toothbrush",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧽",
                name: "sponge",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧯",
                name: "fire extinguisher",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🛒",
                name: "shopping cart",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚬",
                name: "cigarette",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚰️",
                name: "coffin",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪦",
                name: "headstone",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "⚱️",
                name: "funeral urn",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🧿",
                name: "nazar amulet",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪬",
                name: "hamsa",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🗿",
                name: "moai",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪧",
                name: "placard",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🪪",
                name: "identification card",
                var: VarKind::None,
            },
        ],
    ),
    (
        "旗帜",
        &[
            EmojiDef {
                ch: "🇨🇳",
                name: "flag: China",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇭🇰",
                name: "flag: Hong Kong SAR China",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇲🇴",
                name: "flag: Macao SAR China",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇹🇼",
                name: "flag: Taiwan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇯🇵",
                name: "flag: Japan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇰🇷",
                name: "flag: South Korea",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇰🇵",
                name: "flag: North Korea",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇲🇳",
                name: "flag: Mongolia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇳",
                name: "flag: India",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇵🇰",
                name: "flag: Pakistan",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇧🇩",
                name: "flag: Bangladesh",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇱🇰",
                name: "flag: Sri Lanka",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇳🇵",
                name: "flag: Nepal",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇹🇭",
                name: "flag: Thailand",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇻🇳",
                name: "flag: Vietnam",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇱🇦",
                name: "flag: Laos",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇰🇭",
                name: "flag: Cambodia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇲🇲",
                name: "flag: Myanmar",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇵🇭",
                name: "flag: Philippines",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇲🇾",
                name: "flag: Malaysia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇸🇬",
                name: "flag: Singapore",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇩",
                name: "flag: Indonesia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇦🇺",
                name: "flag: Australia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇳🇿",
                name: "flag: New Zealand",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇺🇸",
                name: "flag: United States",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇨🇦",
                name: "flag: Canada",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇲🇽",
                name: "flag: Mexico",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇧🇷",
                name: "flag: Brazil",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇦🇷",
                name: "flag: Argentina",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇨🇱",
                name: "flag: Chile",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇵🇪",
                name: "flag: Peru",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇨🇴",
                name: "flag: Colombia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇬🇧",
                name: "flag: United Kingdom",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇪",
                name: "flag: Ireland",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇫🇷",
                name: "flag: France",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇩🇪",
                name: "flag: Germany",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇹",
                name: "flag: Italy",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇪🇸",
                name: "flag: Spain",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇵🇹",
                name: "flag: Portugal",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇳🇱",
                name: "flag: Netherlands",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇧🇪",
                name: "flag: Belgium",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇨🇭",
                name: "flag: Switzerland",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇦🇹",
                name: "flag: Austria",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇸🇪",
                name: "flag: Sweden",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇳🇴",
                name: "flag: Norway",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇩🇰",
                name: "flag: Denmark",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇫🇮",
                name: "flag: Finland",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇸",
                name: "flag: Iceland",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇵🇱",
                name: "flag: Poland",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇨🇿",
                name: "flag: Czechia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇭🇺",
                name: "flag: Hungary",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇷🇴",
                name: "flag: Romania",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇬🇷",
                name: "flag: Greece",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇹🇷",
                name: "flag: Türkiye",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇷🇺",
                name: "flag: Russia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇺🇦",
                name: "flag: Ukraine",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇮🇱",
                name: "flag: Israel",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇸🇦",
                name: "flag: Saudi Arabia",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇦🇪",
                name: "flag: United Arab Emirates",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇪🇬",
                name: "flag: Egypt",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇿🇦",
                name: "flag: South Africa",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇳🇬",
                name: "flag: Nigeria",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇰🇪",
                name: "flag: Kenya",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇪🇺",
                name: "flag: European Union",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🇺🇳",
                name: "flag: United Nations",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏳️",
                name: "white flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏴",
                name: "black flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏁",
                name: "chequered flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🚩",
                name: "triangular flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏴‍☠️",
                name: "pirate flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏳️‍🌈",
                name: "rainbow flag",
                var: VarKind::None,
            },
            EmojiDef {
                ch: "🏳️‍⚧️",
                name: "transgender flag",
                var: VarKind::None,
            },
        ],
    ),
];
