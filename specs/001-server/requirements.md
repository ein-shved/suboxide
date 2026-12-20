# Requirements

## REQ-001: Music server

suboxide must serve as a music server.

### Scenario: Listen remotely

- WHEN a user wants to listen to music remotely
- THEN the user can connect to suboxide and listen to music, similarly to
  using Navidrome

### Scenario: Accept a limited feature set

- WHEN suboxide lacks a Navidrome capability that no acceptance scenario
  explicitly requires
- THEN that omission is acceptable; full Navidrome feature parity is
  unnecessary

## REQ-002: Partial library updates

An operator must be able to reflect modifications to part of the library
without restarting indexing of the entire library.

### Scenario: Update a changed part of the library

- WHEN the operator updates part of the library after tracks are added,
  modified, or removed
- THEN the library reflects those additions, changes, and removals
- AND indexed tracks elsewhere remain available without a full reindex

## REQ-003: Shared album integrity

Listeners must see a coherent logical album when its tracks span
independently updated parts of the library.

### Scenario: Remove tracks from part of a shared album

- GIVEN one album has indexed tracks in two parts of the library
- WHEN an update removes some or all tracks from one part
- THEN the album still includes its indexed tracks from the other part
- AND its track list, track count, and duration reflect the
  remaining indexed collection

### Scenario: Change metadata in part of a shared album

- GIVEN one album has indexed tracks in two parts of the library
- WHEN an update changes track metadata in one part, including a track's
  album membership
- THEN each affected album's track list, track count, and duration reflect
  the updated indexed collection
- AND indexed tracks in the other part remain available

## REQ-004: FLAC+CUE listening

Listeners must be able to select and listen to individual tracks of a FLAC album image with an external CUE sheet.

### Scenario: Listen to a CUE track

- WHEN a listener opens an indexed FLAC album with an external CUE sheet
- THEN the album shows its individual tracks
- AND selecting a track plays that track with approximate start and end points

## REQ-005: Automatic library updates

suboxide must automatically reflect changes in the music library.

### Scenario: Reflect library changes

- WHEN files or directories in enabled music folders are added,
  changed, removed or moved
- THEN the library reflects those changes without a manual scan
- AND metadata, CUE tracks, artwork and lyrics retain their existing
  behavior
- AND unaffected library parts retain the partial-update guarantees of
  [REQ-002](#req-002-partial-library-updates)

### Scenario: React to changes

- GIVEN automatic updates are enabled on Linux
- WHEN the library changes
- THEN processing is triggered by filesystem notifications rather than
  periodic polling

## REQ-006: Last.fm connection from clients

Listeners must be able to manage their own Last.fm connection from a
compatible client through a discoverable OpenSubsonic extension.

### Scenario: Discover support

- WHEN a client queries the server's supported OpenSubsonic extensions

- THEN it can discover support for managing the listener's Last.fm
  connection

### Scenario: Inspect connection

- WHEN a listener checks their Last.fm connection from the client
- THEN the client can show whether their account is linked

### Scenario: Link an account

- GIVEN Last.fm integration is configured on the server

- WHEN a listener initiates linking from the client and authorizes
  access to their Last.fm account

- THEN their Last.fm account is linked to their suboxide user

- AND subsequent scrobbles use that Last.fm account

### Scenario: Unlink an account

- GIVEN a listener has a linked Last.fm account
- WHEN they unlink it from the client
- THEN their connection is removed
- AND subsequent scrobbles are no longer sent to that Last.fm account

### Scenario: Keep connections personal

- GIVEN another user has a linked Last.fm account
- WHEN a listener manages their own connection from the client
- THEN the other user's connection remains unchanged

### Scenario: Unavailable integration

- GIVEN Last.fm integration is not configured on the server
- WHEN a listener attempts to link their account from the client
- THEN the client can show that integration is unavailable
- AND no successful connection is reported
