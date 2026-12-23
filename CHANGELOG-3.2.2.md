# Trade Data 3.2.2

- Added the built-in Command Console and a local MCP endpoint to the Windows executable.
- Added commands for profiles, contact details, sorted shipments, analytics, CRM, logs, cleanup, and enrichment review.
- Added approval requests for edits and desktop actions, and Windows accessibility controls for operations without a dedicated command.
- Kept the existing SQLite desktop schema and Android/Cloudflare wire format.
- Moved AI orchestration into the connected client. Trade Data owns the queue, the Obscura browser process, and contact approval.
