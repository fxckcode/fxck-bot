import unittest
from unittest.mock import Mock

from community import announce


class ChangelogTest(unittest.TestCase):
    def setUp(self):
        self.release = {"id": 42, "tag_name": "v1.2.3", "draft": False}
        self.history = [{"id": "1", "author": {"id": "moderator"}}]
        self.posts = []

    def discord(self, path, payload=None):
        if path == "/users/@me":
            return {"id": "bot"}
        if payload is not None:
            self.assertEqual(path, "/channels/123/messages")
            self.posts.append(payload)
            self.history.insert(0, dict(payload, author={"id": "bot"}, id="2"))
            return self.history[0]
        self.assertTrue(path.startswith("/channels/123/messages?limit=100"))
        start = 0
        if "&before=" in path:
            cursor = path.split("&before=")[1]
            start = [msg["id"] for msg in self.history].index(cursor) + 1
        return self.history[start:start + 100]

    def test_replay_after_a_full_page_and_renamed_tag_posts_once(self):
        announce(self.release, "123", self.discord)
        self.history[:0] = [
            {"id": str(i), "author": {"id": "other"}} for i in range(102, 2, -1)
        ]
        self.release["tag_name"] = "new-tag"
        announce(self.release, "123", self.discord)
        self.assertEqual(len(self.posts), 1)
        post = self.posts[0]
        self.assertIn("https://github.com/fxckcode/fxck-bot/releases/tag/v1.2.3", post["content"])
        self.assertTrue(post["enforce_nonce"])
        self.assertEqual(post["allowed_mentions"], {"parse": []})

    def test_other_authors_cannot_suppress_a_release(self):
        announce(self.release, "123", self.discord)
        self.history[0]["author"]["id"] = "other"
        announce(self.release, "123", self.discord)
        self.release.update(id=43, tag_name="@everyone <https://example.org>")
        announce(self.release, "123", self.discord)
        self.assertEqual(len(self.posts), 3)
        self.assertNotIn("@everyone", self.posts[-1]["content"])
        self.assertNotEqual(self.posts[0]["nonce"], self.posts[-1]["nonce"])

    def test_draft_is_ignored(self):
        discord = Mock()
        announce(dict(self.release, draft=True), "123", discord)
        discord.assert_not_called()

    def test_missing_history_fails_closed(self):
        self.history.clear()
        with self.assertRaises(RuntimeError):
            announce(self.release, "123", self.discord)
        self.assertFalse(self.posts)

    def test_failed_post_can_be_retried(self):
        def fail_post(path, payload=None):
            if payload:
                raise TimeoutError
            return self.discord(path)

        with self.assertRaises(TimeoutError):
            announce(self.release, "123", fail_post)
        announce(self.release, "123", self.discord)
        self.assertEqual(len(self.posts), 1)

    def test_response_lost_after_delivery_does_not_duplicate(self):
        def lose_response(path, payload=None):
            result = self.discord(path, payload)
            if payload:
                raise TimeoutError
            return result

        with self.assertRaises(TimeoutError):
            announce(self.release, "123", lose_response)
        announce(self.release, "123", self.discord)
        self.assertEqual(len(self.posts), 1)
