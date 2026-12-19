//! A chat message with a title, text and buttons, independent of Discord's library.

/// Discord's limit for the text of an embed.
const MAX_TEXT_CHARS: usize = 4_096;
const CUT: &str = "\n…";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Work in progress or plain information.
    Info,
    Good,
    Notice,
    Warning,
    Bad,
}

impl Tone {
    pub fn color(self) -> u32 {
        match self {
            Self::Info => 0x58_65F2,
            Self::Good => 0x2E_A043,
            Self::Notice => 0xD2_9922,
            Self::Warning => 0xDB_6D28,
            Self::Bad => 0xDA_3633,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Button {
    Link {
        label: String,
        url: String,
    },
    /// `id` comes back when the button is pressed.
    Press {
        label: String,
        id: String,
        enabled: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub tone: Tone,
    pub title: String,
    pub text: String,
    pub footer: String,
    pub buttons: Vec<Button>,
}

impl Card {
    pub fn new(tone: Tone, title: impl Into<String>, text: impl Into<String>) -> Self {
        let mut text: String = text.into();
        if text.chars().count() > MAX_TEXT_CHARS {
            let room = MAX_TEXT_CHARS - CUT.chars().count();
            text = text.chars().take(room).collect();
            // Whole lines only: half a link would show its markup.
            text.truncate(text.rfind('\n').unwrap_or(text.len()));
            text.push_str(CUT);
        }
        Self {
            tone,
            title: title.into(),
            text,
            footer: String::new(),
            buttons: Vec::new(),
        }
    }

    pub fn footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = footer.into();
        self
    }

    pub fn link(mut self, label: &str, url: &str) -> Self {
        self.buttons.push(Button::Link {
            label: label.into(),
            url: url.into(),
        });
        self
    }

    pub fn press(mut self, label: &str, id: String, enabled: bool) -> Self {
        self.buttons.push(Button::Press {
            label: label.into(),
            id,
            enabled,
        });
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_at_a_whole_line() {
        let line = format!("{}\n", "é".repeat(99));
        let card = Card::new(Tone::Info, "t", line.repeat(60));
        assert!(card.text.chars().count() <= MAX_TEXT_CHARS);
        assert_eq!(card.text.lines().count(), 41);
        assert!(card.text.ends_with(&format!("{}\n…", "é".repeat(99))));
        assert_eq!(Card::new(Tone::Info, "t", "short").text, "short");
    }
}
