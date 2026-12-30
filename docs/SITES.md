# Sites

Popular sites, tried on 2026-12-30 with yt-dlp 2026.12.12, on x86_64 Linux with an empty `PATH` and no programs installed beforehand, from one home connection. CI does not repeat this, and sites change.

| Site | Result | Notes |
|---|---|---|
| YouTube | Works | |
| TikTok | Works | One of the two videos tried was refused for the IP address |
| Instagram | Works | Posts with several videos count as playlists, which are not supported |
| X | Works | One of the four links tried was dead, and another showed no video |
| Facebook | Works | One of the two videos tried asked to log in |
| Twitch | Works | Clips. A recording of several hours was downloading when the trial stopped it |
| SoundCloud | Works | Audio |
| Dailymotion | Works | Two of the three videos tried were gone or blocked in this region |
| Bilibili | Works | |
| Streamable | Works | |
| Reddit | Needs a session | It asked to log in: use `--cookies-from-browser`, not tried |
| Vimeo | Does not work | yt-dlp got `403`, or was asked to log in |
