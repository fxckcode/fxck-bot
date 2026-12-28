//! Why a job or a review stopped, as fixed texts that are safe to store and show.
//!
//! Provider answers never reach the history: only one of these kinds does.

use crate::ports::Step;

/// What the dashboard says about a kind of failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub kind: &'static str,
    /// What happened.
    pub text: &'static str,
    /// The same in a few words, to group jobs.
    pub cause: &'static str,
    /// What to do about it.
    pub fix: &'static str,
}

macro_rules! failures {
    ($($name:ident = $kind:literal, $text:literal, $cause:literal, $fix:literal;)*) => {
        $(pub const $name: Failure = Failure { kind: $kind, text: $text, cause: $cause, fix: $fix };)*
        const ALL: &[Failure] = &[$($name),*];
    };
}

failures! {
    ANTHROPIC_AUTH = "anthropic_auth", "Anthropic rejected the API key.", "Anthropic rejects the API key", "Check ANTHROPIC_API_KEY, restart the bot, then retry.";
    ANTHROPIC_RATE = "anthropic_rate", "Anthropic limited the requests.", "Anthropic limits the requests", "Wait a few minutes, then retry. If it repeats, check the limits of your account.";
    ANTHROPIC_DOWN = "anthropic_down", "Anthropic did not answer.", "Anthropic did not answer", "Check Anthropic’s status page, then retry.";
    ANTHROPIC_REFUSED = "anthropic_refused", "Anthropic did not accept the request.", "Anthropic does not accept the requests", "Check ANTHROPIC_MODEL and the credit of your account, then retry.";
    MODEL_REPLY = "model_reply", "The model’s answer could not be used.", "Answers that could not be used", "Retry. If it repeats, try another model.";
    GITHUB_AUTH = "github_auth", "GitHub rejected the app’s credentials.", "GitHub rejects the app’s credentials", "Check GITHUB_APP_ID and the private key, restart the bot, then retry.";
    GITHUB_DENIED = "github_denied", "GitHub did not allow the request.", "GitHub does not allow the requests", "Check the app’s permissions on that repository. The README lists them.";
    GITHUB_RATE = "github_rate", "GitHub limited the requests.", "GitHub limits the requests", "Wait a few minutes, then retry.";
    GITHUB_MISSING = "github_missing", "GitHub could not find the pull request.", "Pull requests that GitHub could not find", "Check that the app is still installed on that repository.";
    GITHUB_DOWN = "github_down", "GitHub did not answer.", "GitHub did not answer", "Check GitHub’s status page, then retry.";
    AGENT_AUTH = "agent_auth", "The agent needs to sign in.", "The agent needs to sign in", "Sign in to the agent as the user that runs the bot, then try again.";
    AGENT_QUOTA = "quota", "The agent ran out of quota.", "The agent ran out of quota", "Wait until the quota renews, or use another agent.";
    AGENT_RATE = "agent_rate", "The agent’s provider limited the requests.", "The agent’s provider limits the requests", "Wait a few minutes, then try again.";
    AGENT_TIMEOUT = "agent_timeout", "The agent took more than 3 minutes.", "The agent took too long", "Try again, or use another agent.";
    AGENT_MISSING = "agent_missing", "The agent could not start.", "The agent could not start", "Check that its command is installed where the bot runs.";
    AGENT_FAILED = "agent_failed", "The agent stopped before finishing.", "The agent stopped before finishing", "Try again. If it repeats, look at the bot’s logs.";
    NOT_INSTALLED = "not_installed", "The GitHub App is not installed on that repository.", "The app is not installed", "Install the app on the repository, then try again.";
    NOT_FOUND = "not_found", "That pull request does not exist.", "The pull request does not exist", "Check the repository and the number.";
    EMPTY_DIFF = "empty_diff", "The pull request has no text changes to review.", "No text changes", "There is nothing to do.";
    BAD_PAYLOAD = "bad_payload", "The bot could not understand the webhook.", "Webhooks that could not be understood", "Send it again from the app’s Recent deliveries on GitHub.";
    TRIAGE_FAILED = "triage_failed", "Triage delivery failed.", "Triage delivery failed", "Check the Discord triage channel permissions and triage database, then retry.";
    INTERRUPTED = "interrupted", "The bot stopped before finishing.", "The bot stopped", "Start it again.";
    UNKNOWN = "unknown", "The job failed before this history existed.", "Failed before this history existed", "Retry it, or look at the bot’s logs.";
}

impl Failure {
    /// The failure stored under `kind`.
    pub fn named(kind: &str) -> Self {
        ALL.iter()
            .copied()
            .find(|f| f.kind == kind)
            .unwrap_or(UNKNOWN)
    }

    /// Classifies an error written by one of this bot's adapters.
    pub fn of(step: Option<Step>, message: &str) -> Self {
        let has = |text: &str| message.contains(text);
        if has("ACP") || has("quota") {
            return match () {
                () if has("authentication required") => AGENT_AUTH,
                () if has("quota") => AGENT_QUOTA,
                () if has("rate limited") => AGENT_RATE,
                () if has("timed out") => AGENT_TIMEOUT,
                () if has("could not start") => AGENT_MISSING,
                () => AGENT_FAILED,
            };
        }
        if has("anthropic") || step == Some(Step::Backend) {
            return match () {
                () if has("returned 401") || has("returned 403") => ANTHROPIC_AUTH,
                () if has("returned 429") => ANTHROPIC_RATE,
                () if has("returned 5") || has("request failed") => ANTHROPIC_DOWN,
                () if has("returned 4") => ANTHROPIC_REFUSED,
                () => MODEL_REPLY,
            };
        }
        if has("the reply was not understood") {
            return MODEL_REPLY;
        }
        if has("triage delivery failed") {
            return TRIAGE_FAILED;
        }
        match () {
            () if has("jwt") || has("401") => GITHUB_AUTH,
            () if has("404") && step == Some(Step::Token) => GITHUB_AUTH,
            () if has("403") => GITHUB_DENIED,
            () if has("429") => GITHUB_RATE,
            () if has("404") => GITHUB_MISSING,
            () => GITHUB_DOWN,
        }
    }

    /// Whether the summaries cannot work again until someone changes something.
    pub fn needs_a_person(self) -> bool {
        [
            ANTHROPIC_AUTH,
            ANTHROPIC_REFUSED,
            AGENT_AUTH,
            AGENT_QUOTA,
            AGENT_MISSING,
        ]
        .contains(&self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_of_every_adapter_get_a_kind() {
        for (step, message, expected) in [
            (
                Step::Backend,
                "anthropic returned 401 Unauthorized",
                ANTHROPIC_AUTH,
            ),
            (
                Step::Backend,
                "anthropic returned 429 Too Many Requests",
                ANTHROPIC_RATE,
            ),
            (
                Step::Backend,
                "anthropic returned 529 <unknown status code>",
                ANTHROPIC_DOWN,
            ),
            (
                Step::Backend,
                "anthropic returned 400 Bad Request",
                ANTHROPIC_REFUSED,
            ),
            (
                Step::Backend,
                "anthropic request failed: timed out",
                ANTHROPIC_DOWN,
            ),
            (Step::Backend, "anthropic response had no text", MODEL_REPLY),
            (Step::Backend, "ACP review timed out", AGENT_TIMEOUT),
            (
                Step::Backend,
                "could not start ACP agent (NotFound)",
                AGENT_MISSING,
            ),
            (
                Step::Backend,
                "ACP authentication required; sign in as the agent's runtime user",
                AGENT_AUTH,
            ),
            (
                Step::Backend,
                "ACP provider quota exhausted; check the provider account or select another model",
                AGENT_QUOTA,
            ),
            (
                Step::Token,
                "github: github returned 401 Unauthorized",
                GITHUB_AUTH,
            ),
            (Step::Token, "jwt: bad key", GITHUB_AUTH),
            (Step::Fetch, "github returned 404 Not Found", GITHUB_MISSING),
            (
                Step::Publish,
                "github returned 403 Forbidden",
                GITHUB_DENIED,
            ),
            (Step::Fetch, "github returned 502 Bad Gateway", GITHUB_DOWN),
            (
                Step::Fetch,
                "github request failed: error sending request",
                GITHUB_DOWN,
            ),
            (Step::Fetch, "triage delivery failed", TRIAGE_FAILED),
        ] {
            assert_eq!(Failure::of(Some(step), message), expected, "{message}");
        }
    }

    #[test]
    fn stored_kinds_are_read_back() {
        for failure in ALL {
            assert_eq!(Failure::named(failure.kind), *failure);
        }
        assert_eq!(Failure::named("something else"), UNKNOWN);
    }
}
