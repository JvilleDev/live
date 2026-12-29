# live-bot

Chat moderation bot for one Twitch channel. It only makes outgoing connections.

## Set up

1. Make the bot's account a moderator of the channel: `/mod <bot account>`.
2. Deploy `crates/live-bot/docker-compose.yml` with the variables:
   - `CHANNEL`: login of the channel to moderate.
   - `DISCORD_WEBHOOK` (optional): bans and raid protection are announced there.
   - `DISCORD_LIVE_WEBHOOK` (optional): the channel where going live is announced.
3. The log prints `SIGN IN NEEDED` with an address and a code. Open it **signed in as the
   bot's account** and confirm. There are no keys or secrets to configure.
4. It starts in observe mode: it logs what it would do. Write `!bot on` in the chat once
   you trust it.

## Commands (broadcaster and moderators)

| Command | What it does |
|---|---|
| `!bot on` / `!bot observe` / `!bot off` | Change mode |
| `!permit user` | Allow one link for 2 minutes |
| `!pardon user` | Lift the ban or timeout and forget the strikes |
| `!strikes user` | Show the strikes |
| `!palabra add ...` / `!palabra del ...` | Ban or allow a word or phrase |
| `!groserias on` / `!groserias off` | Remove plain swearing, or allow it |

## Going live

The bot announces it in the chat (a random greeting for the morning, afternoon or night, category
and title, in a single message) and, with `DISCORD_LIVE_WEBHOOK`, in Discord too.
Each stream is announced once, also if the bot is redeployed, and
`!bot off` silences it. Texts, mention and time zone are under `[stream]`
in `config.toml`.

## Rules

- Advertising viewers or followers, with a link or as a first message: ban at once.
- Insults and attacks, banned words, links, quick bursts, floods, repeats, held keys, long
  messages, capitals, symbols, emotes: warning, 1 minute, 10 minutes, ban. Strikes are
  forgotten after 7 days.
- Plain swearing is allowed unless turned on; then the message is removed, with no strike.
- Every removal is explained in the chat (`notices = false` turns that off).
- Broadcaster, moderators and VIPs are exempt. Subscribers may flood a bit more and use
  capitals, symbols and emotes freely.
- Several newcomers posting the same message: they are timed out and slow and
  followers-only mode go on until 5 quiet minutes.

Edit `/data/config.toml` to change the limits, allowed domains and `banned_phrases` (your own
list, on top of the built-in one). Changes apply within seconds.

`/data` also holds `actions.log` (every action with its message), `state.json` and
`session.json`. The last one is the bot's sign-in in plain text: keep the volume private.
