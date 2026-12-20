# Radio Browser

Find a stream, listen immediately and save it only on request.

## Proposed first release

1. Press `b` to open a full-screen catalog with the search field focused. Keep current playback running. Show popular stations for an empty query. Keep `/` on the main screen for local search.
2. Enter a station name and press Enter to search. Tab switches between the field, optional country and genre filters, and results. Focus results after a successful search. Show name, country, codec and bitrate where available. Prioritize the name on narrow terminals.
3. Use arrows to browse and PgUp/PgDn for pages of 25. Moving the cursor never starts audio. Mark the audible row and saved rows separately. Keep the current preview name visible across searches.
4. In results, Enter previews the selected stream through the existing player. Keep the catalog open. A new preview replaces the previous one. Preserve the original station and playback state across all previews.
5. In results, `a` saves the highlighted row through StationStore, and `*` saves it as a favorite. Show confirmation only after successful persistence. Stay in results. If the saved row is playing, continue without reconnecting and make it the new return station.
6. Esc closes the catalog. If an unsaved preview displaced live playback, reconnect to the return station at the live edge. Preserve paused or idle state when applicable. Closing without preview never interrupts audio.

## Implementation checklist

- [x] Query the [Radio Browser API](https://docs.radio-browser.info/) from a background worker using ureq and serde_json. Identify the app and version, encode parameters, request hidebroken=true, bound response size and timeouts, and retry another mirror on failure. Ignore stale responses after a new search or closing the screen.
- [x] Render loading, empty, offline and retry states. Keep local playback and local search usable when the catalog is unavailable.
- [x] Use a temporary playback target independent of playing_index. Reuse session cancellation. Never persist an unsaved preview as last_station_url, even on shutdown or settings changes. On preview failure restore the return state and keep results visible.
- [x] Accept supported HTTP(S) streams. Prefer url_resolved for preview with url as fallback. Check both against saved URLs before adding. Preserve existing names and metadata on duplicates. Allow favorite promotion. Keep different stream URLs for the same name selectable.
- [x] Map available name, country, genre and format into the existing station schema. Handle save errors without phantom rows. Update help and README.

## Verification

- [x] Check Unicode input, missing metadata and late errors after switching to history.
- [x] Check paused return after two previews and idle return after an error.
- [x] Test A → preview B → save B → preview C → Esc returns to B. Restart with the saved file and verify B appears once. Test duplicate saves and failed writes.
- [x] Check narrow and ASCII-only layouts. Run formatting, Clippy and locked tests. Smoke-test live search, preview and playback of a saved station without querying the catalog again.

## Discovery

Press F2 for the last 50 previews in memory. Cycle countries and genres with the arrow keys or type a custom filter. Choose a minimum bitrate or FLAC with the quality selector.
