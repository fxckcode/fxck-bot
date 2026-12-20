# Deployment

## Recommended topology

- One `fxck-bot` process and one persistent Redis instance.
- Redis and the bot bound to loopback or a private container network.
- A public HTTPS reverse proxy forwarding `/webhook` and `/health` to the bot.
- GitHub App and provider credentials stored outside the repository with least-privilege filesystem access.

The included Compose file provides the bot and Redis, persists Redis data, mounts the GitHub App key read-only, and runs the bot as UID/GID `10001:10001` with a read-only root filesystem.

## Start and inspect

```sh
cp .env.example .env
# Fill .env and place the GitHub App private key at ./github-app.pem.
docker compose up -d
docker compose ps
curl -fsS http://127.0.0.1:3000/health
docker compose logs --since 10m bot
```

Use Caddy, nginx, Traefik, or another maintained reverse proxy for TLS. Forward the body and GitHub signature headers unchanged.

## Updates and rollback

Before updating, back up the Redis volume and record the current commit or image digest. Build the new revision, run its checks, restart the bot, and verify `/health` plus a sandbox webhook. Roll back by restoring the previous revision or image. Avoid running old and new workers against the same queue simultaneously.

## Redis backup and retention

Redis append-only persistence is enabled by Compose. Back up the `redis_data` volume using your platform's documented volume procedure while Redis is quiesced or after creating a consistent Redis snapshot. Test restoration outside production.

The dead-letter list can contain raw webhook payloads. Define a retention period, restrict administrative access, and purge entries after investigation. Never attach raw queue dumps to public issues.

## Credential rotation

Rotate the webhook secret, GitHub App private key, Anthropic key, Discord token, and ACP credentials independently. Restart the bot after changing environment-backed credentials. Revoke exposed credentials before investigating logs.