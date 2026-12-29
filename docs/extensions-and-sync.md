# Extensions and bookmark sync

Both features start off. Use a normal window to configure them. Run a build from this checkout on every participating computer.

## Windows extensions

1. Go to **Settings > Site scripts & styles > Browser extensions**. Enable support.
2. Close every window and reopen the browser. Select **Load unpacked** and choose the folder containing the extension's manifest.json.
3. Leave the folder in place. Use the buttons beside each extension to disable, enable or remove it. Removing it from the profile leaves its source files on disk.

Only use trusted extensions and keep their folders private. Extensions with broad permissions can access sensitive pages and the browser's own interface. WebView2 controls compatibility. There is no Chrome Web Store installer, toolbar action popup or extension sync. Turning the global switch off requires a restart and keeps the installed list for later.

## Connect two computers

1. Make a dedicated empty folder in a file service that syncs locally, such as OneDrive or Syncthing. Keep the folder available offline. Keep both browser profiles outside it.
2. On the first computer open **Settings > Import & export > Encrypted bookmark sync**. Generate a key and save it in a password manager **before** selecting the folder. Treat the key as a secret.
3. Select **Choose folder**. Wait until a gunwale-*.gws file appears on the other computer.
4. Paste the same key on the other computer and select its local copy of that folder. Use **Sync now** on each computer after file delivery, or let the browser check every two minutes while open.

Each computer writes its own AES-256-GCM encrypted snapshot. The pairing key and folder path are stored in the local profile's bookmark-sync.json so background sync works after restart. Anyone with access to that file can decrypt the snapshots. Keep the profile private and outside cloud backups shared with others.

New HTTP and HTTPS bookmarks merge by URL. Local titles take precedence. Folders, order, title edits to existing entries and deletions do not propagate. The device remembers local removals in its snapshot. Reconnecting as a new device or removing its snapshot can bring back bookmarks. URLs with embedded credentials are skipped. Query strings and fragments can still contain sensitive data. Passwords, cookies, history and open tabs are excluded.

**Disconnect** removes the local pairing file. Existing bookmarks and shared snapshots remain. To retire a shared folder, disconnect every computer first. To change keys, use a new empty folder and pair each trusted computer again. A wrong key, damaged snapshot, unavailable folder or size limit (8 MiB per file, 64 MiB total on read) can prevent sync. Check the folder provider and retry with **Sync now**.

This feature connects Gunwale desktops. It does not integrate Android browsers or their account services.

## Verification

Run the normal suite with `cargo test --locked`. On a Windows desktop with WebView2, run the isolated extension test with `cargo test --locked --lib native_extension_lifecycle -- --ignored`.
