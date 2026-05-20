# ntucool

> [!WARNING]
> This is an **unofficial** project. Use it at your own risk, and responsibly.

[NTU COOL](https://cool.ntu.edu.tw) CLI + MCP server + SDK (WIP).

## Usage

How CLI works:

![cool CLI demo](demo/cli.gif)

How MCP works with Claude Code:

![ntucool MCP server driven by Claude Code](demo/mcp.gif)

Check [HTTP Server](#http-server) for usage with clients like Claude.ai / ChatGPT.



## Install

All features are provided by a single binary, `cool` — a CLI, with `cool mcp` running the MCP server. You must install and run it on your machine.

### Claude Code Quickstart

This repo provides a Claude Code plugin. Note that it only contains skills/commands, and the MCP server config, not the `cool` binary.

```
/plugin marketplace add kc0506/ntucool
/plugin install ntucool@ntucool
```

Then run `/ntucool:setup`. It installs the `cool` binary and walks you through login. After that the MCP tools and the `cool` CLI both work; you can skip the rest of this section.

### CLI

For a plain terminal CLI, or to wire the MCP server (`cool mcp`) into Claude Desktop / Cursor, install the `cool` binary directly:

<details>
<summary>Linux / Windows — prebuilt binary (no Rust needed)</summary>

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/kc0506/ntucool/releases/latest/download/ntucool-installer.sh | sh
```

Windows PowerShell:

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://github.com/kc0506/ntucool/releases/latest/download/ntucool-installer.ps1 | iex"
```
</details>

<details>
<summary>macOS, or building from source</summary>

```sh
cargo install ntucool
```

macOS prebuilt binaries aren't available yet — install from source with `cargo` for now.
</details>

Then log in once:

```sh
cool login
```

### Other AI Agents

The core of `ntucool` — the `cool` binary — is agent-framework-agnostic. Any AI agent with shell access and an MCP client can set it up the same way Claude Code does; the usage skill at `plugins/ntucool/skills/ntucool/SKILL.md` works as plain guidance you can hand to any agent.

## CLI


```sh
cool whoami
cool course list
cool grade
cool submission mine --status graded
cool file list --course 57439 --path /
```

`cool --help` for the full command surface.

<details>
<summary>TUI (work in progress)</summary>

Some commands also ship an interactive TUI — e.g. `cool assignment`.
</details>

### Supported CLI commands

| Command | Purpose |
|---|---|
| `cool login` | Interactive ADFS login + save credentials. **CLI-only**. |
| `cool logout [--purge]` | Drop session cookies; `--purge` also deletes credentials.json. **CLI-only**. |
| `cool whoami` | Self profile (includes `login_id` + `primary_email`). |
| `cool course list [--all] [--term <id>]` | List enrolments. |
| `cool course show <course_id>` | Course detail (syllabus, term, teachers). |
| `cool assignment list/info` | Assignment list / detail (see `cool assignment --help`). |
| `cool assignment submit <files…\|--text> -c <course> -a <id>` | Submit an assignment. Prints a preflight + risk summary; confirms interactively (`--i-understand` skips). **Irreversible — creates a graded attempt.** |
| `cool announcement list/show` | Announcements per course. |
| `cool discussion list/show` | Discussion topics. |
| `cool module list/show` | Modules; `list` returns items inline. |
| `cool module download <course> <module>` | Bulk file download with multi-progress bars. **CLI-only**. |
| `cool file ls/download/upload` | File ops. **`upload` is CLI-only**. |
| `cool user get <user_id>` | Look up another user (name + avatar; no email at student privilege). |
| `cool submission mine [--course] [--status]` | Self submissions across one / all active courses. |
| `cool grade [--course <id>]` | Per-course grade summary. |

## MCP

`cool mcp` runs a stdio MCP server. Claude Desktop / Cursor config:

```json
{
  "mcpServers": {
    "ntucool": {
      "command": "cool",
      "args": ["mcp"]
    }
  }
}
```

### Available MCP tools

| Domain | Tools |
|---|---|
| Identity | `whoami`, `users_get` |
| Courses | `courses_list`, `courses_resolve`, `courses_get` |
| Files | `files_list`, `files_search`, `files_get_metadata`, `files_fetch` |
| Assignments | `assignments_list`, `assignments_get`, `assignments_submit` |
| Announcements | `announcements_list`, `announcements_get` |
| Modules | `modules_list`, `modules_get` |
| Discussions | `discussions_list`, `discussions_get` |
| Pages | `pages_list`, `pages_get` |
| PDFs | `pdf_search`, `pdf_extract` |
| Self grading | `submissions_mine`, `grades_get` |

### HTTP Server

For privacy reasons we don't host a shared HTTP MCP server — your credantials grants full read+write access to your entire NTU COOL account, so it has to stay on a machine you control. Run `cool mcp --http` somewhere and expose it over HTTPS. Two common shapes:

1. **Local machine + tunnel** (the path walked through below): your laptop runs `cool mcp --http`, a tunnel like [Cloudflare Tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/) or [Tailscale Funnel](https://tailscale.com/kb/1223/funnel) terminates TLS and forwards to it.
2. **Always-on cloud VM** that already has TLS in front (caddy / nginx + Let's Encrypt, or a host like Fly.io that gives you `https://*.fly.dev`). You still need to `cool login` once on that machine for the SAML flow.

Below we provide an end-to-end example to configure Claude.ai connector via a Cloudflare quick tunnel. The URL is throwaway (changes every restart) — fine for trying things out. Once it works, switch to a named tunnel or your own domain for a stable URL.

1. **Get a public URL.** In one terminal, leave this running:

   ```sh
   cloudflared tunnel --url http://127.0.0.1:8765
   ```

   After a few seconds it prints something like:

   ```
   +--------------------------------------------------------------------------------------------+
   |  Your quick Tunnel has been created! Visit it at (it may take some time to be reachable):  |
   |  https://joy-described-engaging-produces.trycloudflare.com                                 |
   +--------------------------------------------------------------------------------------------+
   ```


2. **Start the HTTP MCP server**, telling it the public URL it sits behind (use the URL from step 1):

   ```sh
   cool mcp --http --public-base https://joy-described-engaging-produces.trycloudflare.com
   ```

   Example output:

   ```
     cool mcp — HTTP listening on http://127.0.0.1:8765
     Public base: https://joy-described-engaging-produces.trycloudflare.com

     Pairing code (rotate with `cool mcp pairing rotate`):

         X3L4-2K3K

     Add to AI client: https://joy-described-engaging-produces.trycloudflare.com/mcp
   ```

   `cool mcp pairing show` prints the same code later if you missed it (handy for headless / ssh setups).

3. **Add the connector to Claude.ai.** Go to <https://claude.ai/settings/connectors> -> "Add custom connector", name it "NTU COOL" (or anything), paste `https://joy-described-engaging-produces.trycloudflare.com/mcp` as the URL.
    <img src="./assets/add-connector.png" alt="Add connector panel" width="400">

4. **Click "Connect".** Claude opens an authorization page in a new tab; paste the pairing code from step 2.
    <img src="./assets/auth.png" alt="Authorization page" width="400">

   Done — Claude.ai gets a long-lived bearer for this connector and stops asking for the pairing code. Subsequent restarts of `cool mcp --http` don't require re-pairing.

#### Managing access

```sh
cool mcp pairing show         # print current pairing code (creates one if missing)
cool mcp pairing rotate       # new code; already-paired connectors unaffected
cool mcp pairing clear        # disable pairing entirely until rotated again

cool mcp token list           # list bearers (showing prefix + label)
cool mcp token revoke <pfx>   # revoke one connector
cool mcp token new            # mint a static bearer for clients that don't speak
                              # OAuth (paste as Authorization: Bearer …) —
                              # e.g. VS Code / Cursor / Claude Code, where stdio
                              # via `cool mcp` is usually simpler anyway
```


## Config

**`write_level`** gates `assignments_submit` (the only write tool). Resolved highest-precedence first:

1. Env `NTUCOOL_WRITE_LEVEL=guarded` — one-off
2. Nearest `.ntucool.json` walking up from cwd — per-project, e.g. `{"write_level": "guarded"}`
3. Default `none`

| Value | Allows |
|---|---|
| `none` (default) | nothing — every submit refused |
| `safe` | only risk-free submissions |
| `guarded` | risky submissions when the caller passes `i_understand=true` |
| `unguarded` | no checks (Canvas is the sole authority) |

**Auto-managed paths** (written by `cool login` / the MCP server, normally no manual edits):

- `$XDG_DATA_HOME/ntucool/session.json` — session cookie
- `$XDG_CONFIG_HOME/ntucool/credentials.json` — optional, mode `0600`
- `$XDG_CACHE_HOME/cool-mcp/` — file/PDF cache (safe to delete)

## Reference

`docs/TOOLS.md` and `plugins/ntucool/skills/ntucool/SKILL.md` carry the full per-tool contract — more comprehensive than this page, but noisier.

## Security

- **Credentials.** `cool login` saves a session cookie under `$XDG_DATA_HOME/ntucool/` and, if you opt in, credentials under `$XDG_CONFIG_HOME/ntucool/credentials.json` (mode `0600`). You choose how the password is stored — plaintext, a `password_cmd` (`pass`, `op`, ...), or not saved at all. Nothing is sent anywhere except NTU COOL itself.
- **Write operations.** Most tools are read-only. The exceptions — `assignment submit` and `file upload` — change state on NTU COOL. `submit` is irreversible (it creates a graded attempt) and prints a preflight summary before proceeding.
- **Abuse.** Please don't abuse the tools this project provides.

## NTU COOL SDK

Under development. See `codegen/` for the current pipeline and `cool-api/` for the generated Rust client.

## How it works

- NTU COOL is built on Canvas LMS, an open-source platform.
- We collect Canvas LMS API schemas from official sources.
- `codegen/` transforms them into a per-language SDK.
- Both the CLI and the MCP server use the generated Rust client for API requests.

### Authentication

NTU COOL does not support Canvas's native API tokens. We therefore emulate NTU's SAML login and extract the session cookies — which currently means typing your student account and password into `cool login`. The cookies are saved to `$XDG_DATA_HOME/ntucool/session.json` and attached to every API request. They expire after ~24h on NTU COOL's side; the next call then transparently re-logs in from saved credentials, or prompts if none were saved.

## License

MIT.
