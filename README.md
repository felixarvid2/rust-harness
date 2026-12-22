# Sele

En AI-agent för Linux, skriven i Rust, med en egen app. Du väljer en mapp och en modell; agenten läser, skriver och kör kommandon där, och frågar innan något ändras.

![Ett samtal där agenten har ändrat en fil och ber om lov att köra testerna](docs/sele.png)

*Bilden är tagen med en låtsasmodell; ändringen och kommandot är riktiga.*

- **Logga in i webbläsaren** med ditt konto hos Claude, ChatGPT (Codex) eller Google (Antigravity).
- **API-nyckel** till DeepSeek, OpenCode, OpenScale, OpenRouter, Anthropic, OpenAI, Gemini, Grok, Mistral, Kimi, GLM, Qwen, MiniMax, Groq med flera, eller en egen adress som talar OpenAI:s, Anthropics eller Geminis protokoll.
- **Modeller på din egen dator**: Ollama, LM Studio, llama-server.
- **Systemagenten och den lokala modellen** i [LFS-bygget](https://github.com/felixarvid2/LFS), när appen körs där.
- Plan, ändrade filer med ångra, MCP-servrar, bilder, tankenivå och flera samtal samtidigt.
- Samma motor i terminalen: `sele run "…"`.

## Installera

Rust 1.93 eller senare och `libxkbcommon` behövs.

```bash
cargo build --release --locked
```

```bash
sudo install -Dm755 target/release/sele /usr/local/bin/sele
sudo install -Dm644 crates/app/data/se.sele.Sele.desktop -t /usr/local/share/applications
sudo install -Dm644 crates/app/data/se.sele.Sele.metainfo.xml -t /usr/local/share/metainfo
sudo install -Dm644 crates/app/data/se.sele.Sele.svg -t /usr/local/share/icons/hicolor/scalable/apps
```

I LFS-bygget: `sudo lpkg install sele`.

Appen använder COSMIC:s verktygslåda och följer skrivbordets tema. Den går under Wayland och X11 (där behövs `libxkbcommon-x11`). Fönstret ritas av processorn, så grafikkortet får sova.

## Konton

| Konto | Inloggning | Program som gör den |
|---|---|---|
| Claude | Pro, Max, Team eller Enterprise | [`claude`](https://code.claude.com/docs) |
| ChatGPT | ditt ChatGPT-konto | [`codex`](https://developers.openai.com/codex) |
| Google | ditt Google-konto | [`agy`](https://antigravity.google) (Antigravity) |

Inloggningen görs av tillverkarens eget, oförändrade program, som också svarar i samtalet. Sele startar programmet, öppnar sidan i webbläsaren och ritar det som sägs. Det är med avsikt: tillverkarna tillåter inte att andra appar använder kontonas inloggning direkt. Saknas programmet finns en knapp som visar och kör tillverkarens installationskommando.

Med en API-nyckel behövs inget av programmen; då sköter Sele allt själv.

## Vad agenten får göra

| Läge | |
|---|---|
| Fråga först | frågar innan något ändras eller körs |
| Ändra filer | ändrar i mappen, frågar om kommandon |
| Helt själv | gör allt utan att fråga |
| Planera | läser och planerar, ändrar inget |

Kommandon körs som du, utan sandlåda. Läs vad som står i frågan innan du svarar, och använd *Helt själv* bara där det inte gör något om det blir fel.

## I LFS-bygget

Finns `/etc/ai/agent.toml` visas *Datorns egen AI* i inställningarna:

- **Systemagenten**: goose, med sina egna verktyg och sina egna frågor via polkit. Sele talar med den över ACP, som panelens applet gör.
- **Den lokala modellen**: llama-server, på porten i `[local]`. Den startas med `sudo ai-local on`.
- **Låt alla modeller titta på systemet**: byggets MCP-servrar för tjänster, paket, nätverk och hårdvara, bara för att läsa. Av från början, eftersom det som läses skickas till leverantören du har valt.

## Terminalen

```bash
sele key deepseek
```

```bash
sele run -m deepseek/deepseek-v4-pro "Vad gör projektet?"
```

`sele --help` visar resten. Svar på frågor om lov ges i terminalen; utan terminal nekas de, om inte `--mode` säger annat.

## Kortkommandon

| | |
|---|---|
| Enter / Skift+Enter | skicka / ny rad |
| Ctrl N | nytt samtal |
| Ctrl K | byt modell |
| Ctrl B | samtalslistan |
| Ctrl , | inställningar |
| Ctrl Y / Ctrl D | tillåt / neka |
| Ctrl V | klistra in text eller bild |
| Esc | stäng, eller avbryt agenten |

## Filer

| | |
|---|---|
| `~/.config/sele/config.toml` | inställningar, egna leverantörer, MCP-servrar |
| `~/.local/share/sele/keys.json` | API-nycklarna, i klartext men läsbara bara för dig |
| `~/.local/share/sele/sessions/` | samtalen |

Nycklar läses också ur miljön (`DEEPSEEK_API_KEY` och så vidare). `AGENTS.md` eller `CLAUDE.md` i mappen följer med som instruktioner.

## Koden

`crates/core` är motorn utan fönster: leverantörer, protokoll, agentloop, verktyg och de andra programmens protokoll. `crates/app` är fönstret och kommandoraden. `tools/fake_llm.py` är en låtsasmodell att prova mot, utan nät och utan kostnad.

```bash
cargo test --workspace
```

Licens: MIT.
