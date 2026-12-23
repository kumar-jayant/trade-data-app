# Trade Data 3.2.0

## Upgrade an existing 3.1 installation

1. Sync all phone changes and resolve conflicts on 3.1. Verify the latest contacts on Windows. Back up the local database and private pairing files, then close both apps. Keep the original backups.
2. Extract the 3.2 Worker package on the original setup PC. Verify that your existing device-keys.json is still present in the private folder described below. Run `node setup.mjs` with the same account and verify the existing database ID and Worker name. This reuses the device keys. The schema update preserves D1 lead revisions. The new Worker refuses old contact clients to prevent data loss.
3. Open Windows 3.2 first. The first upgrade of an existing database automatically saves a SQLite copy beside it before adding new fields. Connect and sync with the existing Windows key. Check the lead list and address any conflicts. For an outstanding legacy cloud edit, compare both sides and manually reconcile on Windows before keeping Windows.
4. Install Android 3.2 and sync. Keep the existing app installed until all edits are safely on Windows. Debug APK signatures can differ between builds. If Android refuses an update, verify the backup and synced edits before replacing an old installation. Pair again only if needed.
5. Verify both directions with a test lead. Add a second email on Android, sync, check Windows, then edit a phone on Windows and verify Android. Keep a full local backup for local-only work.

The D1 snapshot includes original shipment fields, which may contain source contact information. Saved Opportunity contacts, non-lead activity, review proposals, agent requests and enrichment jobs stay on the PC. Only approved lead contacts sync to the companion. Previously uploaded backups are unaffected.

## Set up once on your Windows PC

1. Install [Node.js 24 LTS](https://nodejs.org/). Extract **all** files from the Cloudflare package into one folder. Open that folder in Terminal.
2. Run `node setup.mjs`. Enter your Cloudflare Account ID on your PC and authorize Wrangler in the browser. Choose your existing account. If prompted to set up a workers.dev subdomain, choose a name.
3. Check that the displayed database ID belongs to your dedicated **trade-data-db**. Type **DEPLOY** to apply the additive schema and deploy the Worker. If you already use a Worker with the displayed name for another purpose, cancel. Paste the resulting HTTPS workers.dev address into the terminal to verify both keys.
4. The script stores two generated keys in a private local file under `%LOCALAPPDATA%\TradeData-Cloudflare\<database-id>`. Keep a private copy in a password manager. Never share the keys in chat or GitHub. Setup does not transfer customer data.
5. Back up Windows data in Settings before upgrading. In **Companion** enter the Worker URL and **WINDOWS_KEY**. Use a test database first if you have a separate test Worker and D1. The consent checkbox authorizes upload of the filtered trade database, including contact data. Connect only when you approve the transfer. The first connection binds one Windows database to one D1 workspace.
6. Install the Android test APK. Enter the same URL and **ANDROID_KEY**. Open a lead, edit a phone number, tap **Save changes and sync**, then choose **Sync now** on Windows. Keep the Windows key off the phone. Android is a companion for existing Windows leads, with offline editing, shipment summaries and reminders.

## Operation

- Windows holds its pairing key in memory. Reconnect after restarting. Android saves an encrypted copy of the CRM cache on the device. The URL must be your own workers.dev endpoint. Neither app needs a Cloudflare account token.
- The deployment is single-business. Each device key grants access to all leads. Windows alone can create leads, publish status, read the filtered backup and send trade records. A lost key must be rotated in the Worker secrets and local key file. Disconnect stops future sync and leaves the cloud copies intact.
- CRM sync runs roughly every 30 seconds while active. The phone refreshes on the buyer list and periodically in the background. When edits conflict, compare both complete lead versions before selecting one. Only the chosen version survives. Mobile edits work while Windows is off.
- Windows saves a filtered SQLite copy and a queryable D1 **trade_records** view on first sync, approximately daily while connected, and on **Back up to D1 now**. CRM updates continue between snapshots. Check the timestamp on Companion. A failed transfer keeps the last complete backup. Allow storage for two copies of both the database and indexed trade data during refresh. Check D1 usage and limits as the business grows. Never discard local backups.
- Browser profiles, passwords and files outside SQLite stay local. The raw database can include sensitive business data. This build does not configure paid storage or external file hosting. Scheduled Android alerts work without Firebase. Optional push needs a private Android build with google-services.json and a matching FCM_SERVICE_ACCOUNT Worker secret. Notification delivery is not instantaneous in the scheduled build.
- To recover the latest cloud copy, run `node recover.mjs YOUR-DATABASE-ID` on the setup PC. The script checks SQLite integrity and writes a separate file alongside the private configuration. Disconnect sync, back up the current PC and use Settings → Restore on the recovered file. Review changes before reconnecting. Recovery does not overwrite an existing recovered file.
- If moving from an earlier Supabase test build, finish syncing outstanding phone edits with the former version first. Keep a local backup of the up-to-date Windows database. This version seeds Cloudflare from Windows and cannot read unsynced data left only on the older phone. CI debug builds may have different signing keys. Never uninstall until pending edits are backed up.
