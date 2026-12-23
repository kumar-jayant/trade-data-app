# Trade Data 3.2.1 for Windows

Close Trade Data 3.2.0, keep a backup of the data folder, and extract the complete ZIP into a new folder. Launch `trade_data_app.exe`. It uses your existing data folder unless `TDA_DATA_DIR` is set. It verifies a pre-upgrade SQLite backup before applying the desktop migration.

Check that shipments, CRM leads, contacts, and collection settings are present. Your existing Cloudflare Worker and Android installation use the same sync format.

To run enrichment, install a supported Codex CLI and the standard Obscura Windows build if either is missing. Run `codex login` once and sign in with ChatGPT. In **Settings → AI Enrichment**, enable the feature, choose any missing executable paths, and use **Test connection**. Keep `trade-agent.exe` and `ENRICHMENT.md` next to the app. See [ENRICHMENT.md](ENRICHMENT.md) for queue and review instructions.

If the connection check reports an isolation, authorization, or version problem, resolve the displayed error before starting an AI batch. You can inspect Lead and Opportunity counts in **Enrichment → Queue diagnostics**. For an interrupted batch, select the paused jobs, click **Resume**, and start a new batch. Use **Data & System → Report** to export a standard diagnostic ZIP.

To roll back, close 3.2.1. Keep the current SQLite database and its WAL and SHM files together in a separate backup folder. Restore the verified `backup_pre_321_*.sqlite` snapshot as `trade_data.sqlite` and start 3.2.0. Changes made after the snapshot remain in the database you saved separately.
