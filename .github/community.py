"""Announce a published fxck-bot release in the public Discord changelog."""

import json
import os
import sys
from http.client import HTTPSConnection
from urllib.parse import quote


def discord(path, payload=None):
    headers = {
        "Authorization": "Bot " + os.environ["COMMUNITY_BOT_TOKEN"],
        "User-Agent": "DiscordBot (https://github.com/fxckcode/fxck-bot, 1.0)",
        "Content-Type": "application/json",
    }
    connection = HTTPSConnection("discord.com", timeout=20)
    try:
        body = json.dumps(payload) if payload is not None else None
        connection.request("POST" if body else "GET", "/api/v10" + path, body, headers)
        response = connection.getresponse()
        if response.status != 200:
            raise RuntimeError(f"Discord returned HTTP {response.status}")
        return json.load(response)
    finally:
        connection.close()


def announce(release, channel, request=discord):
    if release["draft"]:
        return
    if not channel.isascii() or not channel.isdecimal():
        raise ValueError("Expected a numeric changelog channel ID")

    release_id = str(release["id"])
    marker = f"-# GitHub release ID: {release_id}"
    bot = request("/users/@me")["id"]
    messages = f"/channels/{channel}/messages"
    before = ""
    while True:
        page = request(f"{messages}?limit=100{before}")
        # Discord also returns [] when Read Message History is missing.
        if not page and not before:
            raise RuntimeError("Check channel history permissions and the welcome message")
        for message in page:
            if message["author"]["id"] == bot and message["content"].endswith("\n" + marker):
                print(f"Already announced release {release_id}")
                return
        if len(page) < 100:
            break
        before = "&before=" + page[-1]["id"]

    tag = quote(release["tag_name"], safe="")
    url = f"https://github.com/fxckcode/fxck-bot/releases/tag/{tag}"
    request(messages, {
        "content": f"**fxck-bot {tag}** is available!\n{url}\n{marker}",
        "allowed_mentions": {"parse": []},
        "nonce": release_id,
        "enforce_nonce": True,
    })
    print(f"Announced release {release_id}")


if __name__ == "__main__":
    announce(json.load(sys.stdin), os.environ["COMMUNITY_CHANGELOG_CHANNEL_ID"])
