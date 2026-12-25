# Scenario format

A scenario is one JSON file that puts the app into one state: server answers, event
streams and a list of UI actions. It drives the mock transport, so no server runs.

Files are in `app/crates/client/scenarios/`, shared seeds in `scenarios/seeds/`. The loader
is `client::mock::Scenario`. A debug build of the app opens one with
`quecto-harness-app --scenario NAME`, which applies the seed and preferences but runs no
actions. The capture harness in `parity/` runs the actions.

## Top level

| field | type | default | meaning |
| ----- | ---- | ------- | ------- |
| `name` | string | required | the file name without `.json` |
| `seed` | object | `{}` | server data, below |
| `seeds` | string[] | `[]` | seed files loaded first, in order; `seed` goes on top |
| `clock` | RFC 3339 string | `2026-12-24T12:00:00Z` | the instant the app clock reports |
| `timezone` | IANA name | `UTC` | the zone times are formatted in |
| `scheme` | `light`, `dark` | `light` | colour scheme |
| `mode` | `execute`, `plan` | `execute` | the composer's mode at start |
| `width`, `height` | integer | `1280`, `800` | window content size in points |
| `scale` | number | `2` | pixel ratio |
| `prefs` | object | `{}` | stored preferences, below |
| `actions` | Action[] | `[]` | UI actions in order |
| `hover`, `focus`, `press` | element name | none | the element hovered, focused or held at capture, applied after `actions` |
| `animation_ms` | integer or null | null | capture this long after the last action; null captures the settled frame |

## Preferences

```json
{ "sidebar": true, "folded_projects": ["/p/a"], "expanded_projects": [], "reduced_motion": false }
```

## Seed

```json
{
  "routes": {
    "GET /api/state": { "body": {} },
    "GET /api/sessions?project=/Users/demo/app": { "body": { "sessions": [] } },
    "GET /api/sessions/sess_a": { "body": {} },
    "POST /api/sessions/sess_a/message": {
      "status": 202,
      "body": { "state": "preflight", "queued": false, "seq": 7, "attachments": [] },
      "emit": [
        { "session": "sess_a", "after_ms": 0, "frame": { "type": "status", "state": "streaming" } },
        { "session": "sess_a", "after_ms": 40, "frame": { "type": "delta", "text": "Hello" } }
      ]
    }
  },
  "feed": { "states": {}, "running": {} },
  "events": { "sess_a": [ { "at_ms": 0, "frame": { "type": "status", "state": "streaming" } } ] }
}
```

### Routes

- A key is `METHOD path`, optionally `?name=value&...`, written without percent escapes.
- A request matches when method and path are equal and every parameter in the key equals
  the request's. Extra request parameters are ignored. The key with the most parameters
  wins.
- A value has `status` (200), `body` (JSON; absent is an empty body), `file` and
  `content_type` (bytes from a path relative to the scenario folder, in place of `body`),
  `delay_ms` (0), `hang` (never answers), `lost` (the request is acted on and the answer
  never arrives) and `emit`.
- An unlisted `GET` answers 404 with `{"error":"No such endpoint: check the path"}`. An
  unlisted write answers 200 with `{}`.
- A later seed replaces a route by its whole key.

### Events

- `events.<session>` is delivered on that session's stream. `at_ms` counts from when the
  stream opens.
- `emit` frames are delivered `after_ms` after the route answered.
- `frame` is the JSON of one SSE `data:` line; its `type` is the event name. A frame with
  no `seq` takes the next one after the snapshot's `last_seq`. A stream opened with
  `from=N` skips frames numbered N or lower.
- `feed` is the `states` event that opens the stream of all sessions. An emitted frame
  with `"session": "*"` is a `state` event on it.
- When seeds merge, `events.<session>` and `feed` are replaced whole.

## Actions

Each action is an object with one verb.

| action | effect |
| ------ | ------ |
| `{"click": name}` | primary click at the element's centre |
| `{"right_click": name}` | secondary click |
| `{"double_click": name}` | two primary clicks |
| `{"hover": name}` | move the pointer to the element's centre |
| `{"type": text}` | type into the focused element |
| `{"key": "Enter"}` | one key press; modifiers join with `+`, as in `cmd+k` |
| `{"scroll": name, "to": "top"}` | scroll to `top`, `end` or a number of points from the top |
| `{"wait": 200}` | advance the clock and timers by this many ms |
| `{"emit": {"session": "s", "frame": {}}}` | deliver one frame now |

## Element names

A name is a GPUI element's debug selector.

- Form: `area.part`, lower case, words joined with `_`. The area is the surface the element
  is in, such as `composer.input` or `transcript.scroller`.
- One element of a repeating set adds `:key`, the data's own id or a zero-based index, as
  in `permission.allow:perm_1`. Everything after the first `:` is the key.
- A name matches at most one element on screen.

Transcript item ids are those of `client::transcript`: stored rows use a letter and the
sequence number, such as `u7`, tool rows use the call id, and live rows use `<prefix>-<n>`.
