# Security policy

## Reporting a vulnerability

Please do not report security vulnerabilities in public issues. Contact the repository owner privately through GitHub so the report can be assessed before details are disclosed publicly. Include the affected version or commit, impact, and steps to reproduce when safe to do so.

## Deployment notes

- Keep `.env` and the GitHub App private key outside source control.
- Restrict the private key file to its owner (`chmod 600`) and mount it read-only.
- Grant the GitHub App only the repository permissions listed in the README.
- Keep the bot and Redis ports bound to loopback behind an HTTPS reverse proxy.
- Rotate exposed credentials promptly and review webhook delivery logs after a suspected compromise.
