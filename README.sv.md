# Loriner

[English](README.md) · **Svenska**

En AI-agent för Linux, skriven i Rust, med en egen app. Du väljer en mapp och en modell; agenten läser, skriver och kör kommandon där, och frågar innan något ändras. Du kan också ha självständiga agenter, som har egna uppgifter och tider och arbetar medan du gör annat.

*En loriner är den som smider metalldelarna till en sele – på engelska a harness.*

![Ett samtal där agenten har ändrat en fil och ber om lov att köra testerna](docs/loriner.png)

![En agents sida med det den har gjort och en fråga som väntar på svar](docs/agents.png)

*Bilderna är tagna med en låtsasmodell; ändringen och kommandona är riktiga.*

- **Logga in i webbläsaren** med ditt konto hos Claude, ChatGPT (Codex) eller Google (Antigravity).
- **API-nyckel** till DeepSeek, OpenCode, OpenScale, OpenRouter, Anthropic, OpenAI, Gemini, Grok, Mistral, Kimi, GLM, Qwen, MiniMax, Groq med flera, eller en egen adress som talar OpenAI:s, Anthropics eller Geminis protokoll.
- **Modeller på din egen dator**: Ollama, LM Studio, llama-server.
- **Systemagenten och den lokala modellen** i [LFS-bygget](https://github.com/felixarvid2/LFS), när appen körs där.
- **Självständiga agenter** med namn, instruktioner, minne, färdigheter och rutiner.
- Plan, ändrade filer med ångra, MCP-servrar, bilder, tankenivå och flera samtal samtidigt.
- Samma motor i terminalen: `loriner run "…"`.
- På svenska och engelska. Språket följer datorn och kan ändras under *Inställningar → Allmänt*.

## Installera

På Pop!_OS och Ubuntu 24.04, Debian 13, och senare: ladda ner `.deb`-filen från [versionerna](https://github.com/felixarvid2/rust-harness/releases/latest), och i mappen där den ligger:

```bash
sudo apt install ./loriner_*_amd64.deb
```

I LFS-bygget: `sudo lpkg install loriner`.

### Från källkoden

Rust 1.93 eller senare och `libxkbcommon` behövs.

```bash
cargo build --release --locked
```

```bash
sudo install -Dm755 target/release/loriner /usr/local/bin/loriner
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.desktop -t /usr/local/share/applications
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.metainfo.xml -t /usr/local/share/metainfo
sudo install -Dm644 crates/app/data/io.github.felixarvid2.Loriner.svg -t /usr/local/share/icons/hicolor/scalable/apps
```

`tools/deb.sh` gör `.deb`-filen, i `target/deb`.

Appen använder COSMIC:s verktygslåda och följer skrivbordets tema. Den går under Wayland och X11 (där behövs `libxkbcommon-x11`). Fönstret ritas av processorn, så grafikkortet får sova.

## Konton

| Konto | Inloggning | Program som gör den |
|---|---|---|
| Claude | Pro, Max, Team eller Enterprise | [`claude`](https://code.claude.com/docs) |
| ChatGPT | ditt ChatGPT-konto | [`codex`](https://developers.openai.com/codex) |
| Google | ditt Google-konto | [`agy`](https://antigravity.google) (Antigravity) |

Inloggningen görs av tillverkarens eget, oförändrade program, som också svarar i samtalet. Loriner startar programmet, öppnar sidan i webbläsaren och ritar det som sägs. Det är med avsikt: tillverkarna tillåter inte att andra appar använder kontonas inloggning direkt. Saknas programmet finns en knapp som visar och kör tillverkarens installationskommando.

Med en API-nyckel behövs inget av programmen; då sköter Loriner allt själv.

## Vad agenten får göra

| Läge | |
|---|---|
| Fråga först | frågar innan något ändras eller körs |
| Ändra filer | ändrar i mappen, frågar om kommandon |
| Helt själv | gör allt utan att fråga |
| Planera | läser och planerar, ändrar inget |

Kommandon körs som du, utan sandlåda. Läs vad som står i frågan innan du svarar, och använd *Helt själv* bara där det inte gör något om det blir fel.

## Självständiga agenter

Under *Agenter* i listan skapar du en från en mall – en som läser nyheterna, en som håller ett öga på datorn, en som bygger och testar ett projekt, en som följer ett ämne – eller från början. Var och en har:

- **Rutiner**: ”varje dag 07:00”, ”vardagar 8:30”, ”var 30:e minut”, ett datum eller cron. Den kan också vakna av sig själv och se efter vad som är bra att göra.
- **Minne**: högst 6000 tecken, som den sköter själv och läser varje gång. Du kan läsa och ändra det.
- **Färdigheter**: det den har lärt sig göra, som `SKILL.md`-filer. Egna för alla agenter läggs i `~/.config/loriner/skills/NAMN/SKILL.md`.
- **En egen mapp**, egen modell och egna rättigheter.

Varje gång den vaknar är ett nytt samtal, som du kan öppna och fortsätta. Har den inget att berätta är den tyst. Annars får du en notis. Vill den göra något den inte får frågar den, i fönstret och i notisen, och väntar på dig i upp till tolv timmar. *Tillåt alltid* sparas som en regel som du kan ta bort igen.

Det här håller dem i schack: högst 24 gånger om dagen, 30 minuter per gång och om du vill ett belopp per dag; tre fel i rad pausar agenten; meddelanden mellan agenter är avstängda från början och går högst fyra led; och ändringar i Loriners egna inställningar, deras eller någon annan agents, kräver alltid ditt ja om du inte har valt *Helt själv*. Ingen tittar på medan de arbetar, och det de läser på nätet kan försöka lura dem. Låt dem därför fråga, och ge dem bara det de behöver.

De arbetar så länge fönstret är öppet. *Arbeta även när fönstret är stängt* startar en liten tjänst i din egen systemd. I terminalen:

```bash
loriner agents new keeper
```

```bash
loriner agents run system-keeper "Varför startar datorn långsamt?"
```

`loriner agents help` visar resten. `loriner agents tell` passar i skript, när något annat än klockan ska väcka en agent.

## I LFS-bygget

Finns `/etc/ai/agent.toml` visas *Datorns egen AI* i inställningarna:

- **Systemagenten**: goose, med sina egna verktyg och sina egna frågor via polkit. Loriner talar med den över ACP, som panelens applet gör.
- **Den lokala modellen**: llama-server, på porten i `[local]`. Den startas med `sudo ai-local on`.
- **Låt alla modeller titta på systemet**: byggets MCP-servrar för tjänster, paket, nätverk och hårdvara, bara för att läsa. Av från början, eftersom det som läses skickas till leverantören du har valt.

## Terminalen

```bash
loriner key deepseek
```

```bash
loriner run -m deepseek/deepseek-v4-pro "Vad gör projektet?"
```

`loriner --help` visar resten. Svar på frågor om lov ges i terminalen; utan terminal nekas de, om inte `--mode` säger annat.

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
| `~/.config/loriner/config.toml` | inställningar, egna leverantörer, MCP-servrar |
| `~/.local/share/loriner/keys.json` | API-nycklarna, i klartext men läsbara bara för dig |
| `~/.local/share/loriner/sessions/` | samtalen |
| `~/.local/share/loriner/agents/` | agenterna: `agent.toml`, `memory.md`, `skills/` och `files/` för var och en |

Nycklar läses också ur miljön (`DEEPSEEK_API_KEY` och så vidare). `AGENTS.md` eller `CLAUDE.md` i mappen följer med som instruktioner.

## Koden

`crates/core` är motorn utan fönster: leverantörer, protokoll, agentloop, verktyg, de andra programmens protokoll och de självständiga agenterna (`bots`). `crates/app` är fönstret och kommandoraden. `tools/fake_llm.py` är en låtsasmodell att prova mot, utan nät och utan kostnad.

```bash
cargo test --workspace
```

`vendor/iced_tiny_skia` är den del av COSMIC:s verktygslåda som ritar fönstret, gjord snabbare; vad som är ändrat står i dess README.

### Är den bra?

`tools/eval/run.py` ger riktiga modeller arton små uppgifter, som att hitta ett fel, byta namn på något i ett helt projekt eller få ut något ur en lång logg, och kontrollerar vad de gjorde. Deras kommandon körs i en låda (`bubblewrap`), och det kostar vad modellerna kostar. Två versioner kan jämföras:

```bash
python3 tools/eval/run.py -m deepseek/deepseek-v4.1-flash -o ny.jsonl
```

```bash
python3 tools/eval/run.py --show gammal.jsonl ny.jsonl
```

Det modellerna snubblade på fick avgöra vad motorn hjälper dem med. Den säger hur det är, och tjatar inte:

- En ändring där raderna kopierats med radnummer eller fel indrag görs ändå. Går det inte visar svaret de rader som är närmast.
- En fil som inte går att tolka efter en ändring påtalas genast.
- Ett anrop där något saknas får veta vad som saknades.
- Turen är inte slut medan en fil som efterfrågats saknas, eller medan ändrad kod aldrig har körts.
- Blir samtalet för långt försvinner gamla stora resultat först, och först därefter sammanfattas det.

Motorns fart, utan modell:

```bash
cargo run --release -p loriner-core --example speed
```

En ny version: höj versionen i `Cargo.toml` och berätta vad som är nytt i `docs/releases/vX.Y.Z.md`. När båda är ihopslagna till `main` byggs och publiceras `.deb`-filen.

Licens: MIT.
