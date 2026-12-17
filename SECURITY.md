# Security policy

## Reporting a vulnerability

Please report security issues **privately** through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Don't open a public issue.

Include what you found, how to reproduce it, and the version (`refdesk version`). You'll get an acknowledgement, and a fix or a plan once the report is confirmed.

## Supported versions

Only the latest release gets security fixes while RefDesk is at 0.x.

## Scope

In scope, for example:

- The crawler reaching addresses it should block: loopback, private, link-local, cloud metadata, including through redirects or DNS.
- The MCP server writing, crawling or deleting anything, or returning more than its limits.
- Crawls escaping the source's host scope or ignoring robots.txt.
- Corrupted or inconsistent index state that is served without a warning.
- Document content or sensitive headers appearing in logs.

Out of scope: content of the documentation sites you choose to index, and denial of service by indexing very large sites with raised limits.
