# Loriner

[English](README.md) · **Svenska**

En AI-agent för Linux, skriven i Rust, med en egen app. Du väljer en mapp och en modell; agenten läser, skriver och kör kommandon där, och frågar innan något ändras. Du kan också ha självständiga agenter, som har egna uppgifter och tider och arbetar medan du gör annat.

*En loriner är den som smider metalldelarna till en sele – på engelska a harness.*

![Ett samtal där agenten har ändrat en fil och ber om lov att köra testerna](docs/loriner.png)

![En agents sida med det den har gjort och en fråga som väntar på svar](docs/agents.png)

![En grupps tavla, där flera agenter arbetar samtidigt](docs/groups.png)

![En agents webbläsare, som användaren har tagit över för att logga in](docs/browser.png)

*Bilderna är tagna med en låtsasmodell; ändringen och kommandona är riktiga.*

- **Logga in i webbläsaren** med ditt konto hos Claude, ChatGPT (Codex) eller Google (Antigravity).
- **API-nyckel** till DeepSeek, OpenCode, OpenScale, OpenRouter, Anthropic, OpenAI, Gemini, Grok, Mistral, Kimi, GLM, Qwen, MiniMax, Groq med flera, eller en egen adress som talar OpenAI:s, Anthropics eller Geminis protokoll.
- **Modeller på din egen dator**: Ollama, LM Studio, llama-server.
- **Systemagenten och den lokala modellen** i [LFS-bygget](https://github.com/felixarvid2/LFS), när appen körs där.
- **Självständiga agenter** med namn, instruktioner, minne, färdigheter och rutiner.
- **Grupper av agenter** som delar tavla och chatt och arbetar samtidigt. De kan också nås från Linear.
- **En webbläsare** åt agenterna, som du kan se och ta över.
- **Webbsökning** åt agenterna, med en nyckel till Brave, Tavily eller Exa, eller en egen SearXNG.
- **Gmail** åt agenterna: söka, läsa, sortera, skriva utkast och skicka.
- **Gå tillbaka** till en tidigare fråga, med filerna eller utan, eller grena av från vilket svar som helst.
- **Säg något medan den arbetar**, så får den veta det vid nästa steg.
- **Git i fönstret**: se vad som är ändrat, gör en commit, och låt ett samtal få en egen arbetskopia.
- **Sök** i alla samtal, **`@fil`** och **`/promptar`** när du skriver, och färdigheter (skills).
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

## Samtalet

**Medan den arbetar** kan du skriva vidare. En agent med API-nyckel, och Codex, får det vid nästa steg; de andra när de är klara.

**Gå tillbaka** med pilen bredvid en fråga. Den läggs där du skriver, så att du kan fråga på ett annat sätt. Filerna som har ändrats sedan dess kan också gå tillbaka, vem som än ändrade dem: det som agentens verktyg har skrivit alltid, och i ett git-projekt även det som dess kommandon har gjort. Filer som git ignorerar, eller som är över 1 MB, är bara kända om agentens verktyg har skrivit dem. Inget går förlorat förrän du skickar något nytt. Grentecknet under ett svar gör ett nytt samtal därifrån.

**`@`** hittar en fil i mappen. **`/`** hittar en sparad prompt: `/review`, `/init` eller dina egna, som `NAMN.md` i `.loriner/prompts` i projektet eller i `~/.config/loriner/prompts`. De i `.claude/commands` hittas också. `$ARGUMENTS` är det du skriver efter namnet.

**Färdigheter** (skills) är instruktioner för vissa uppgifter, som `NAMN/SKILL.md` i `.agents/skills` eller `.claude/skills` i projektet, eller i `~/.config/loriner/skills`. Agenten ser en rad om var och en, och läser hela när den har nytta av den.

**Ändringar** (grentecknet högst upp, i ett git-projekt) visar det som inte är sparat i en commit. Välj filerna, skriv vad de gör och spara.

**En egen arbetskopia**, i mappmenyn för ett nytt samtal, låter det arbeta på en gren i en mapp bredvid din, så att flera kan ändra samma projekt samtidigt. *Ta hem och avsluta* slår ihop den med grenen du var på. Går de två inte ihop slås inget ihop, och du får veta det. Samtalet fortsätter i din mapp. Det som git ignorerar i kopian försvinner med den, och räknas upp först.

Ett projekt som har egna program i sina git-inställningar, andra än git-lfs, läses inte igenom: git skulle köra dem.

Under prickarna bredvid ett samtal kan du byta namn på det, fästa det överst, kopiera det eller spara det som Markdown. Vad modellerna har läst, skrivit och kostat står under *Inställningar → Förbrukning*.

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

## Grupper

Under *Grupper* arbetar flera agenter tillsammans. Det finns två mallar, ett lag som bygger och ett som tar reda på saker, eller så väljer du medlemmarna själv. En grupp har:

- **En tavla** med ärenden. Skriv vad som ska göras och ge det till en av dem, eller till den som leder, som får dela upp det och ge ut delarna. Ett ärende kan vänta på ett annat. Det som är färdigt hamnar under *Att granska*, åt dig.
- **En chatt**, och en tråd på varje ärende. `@namn` väcker den du menar, och de kan ropa på varandra på samma sätt.
- **En mapp** som de delar. I ett git-projekt får varje ärende en egen gren och ett eget arbetsträd, så att många kan ändra i koden samtidigt. Inget slås ihop av sig självt.

Högst sex agenter arbetar samtidigt; `together` i `config.toml` ändrar det. En grupp vilar efter 40 körningar utan ett ord från dig, och då finns en knapp för att fortsätta. Vad var och en får göra ställs in på den agenten, och dess frågor syns också på tavlan. Många agenter kostar många gånger så mycket som en.

```bash
loriner groups new build -C ~/src/mitt-projekt
```

```bash
loriner groups add BYGG "Lägg till ett mörkt tema"
```

`loriner groups help` visar resten.

### Från Linear

En agent kan vara en egen app i ditt [Linear](https://linear.app/developers/agents), med eget namn och eget `@`. Det som delegeras till den där, eller där den nämns, blir ett ärende på tavlan här, och svaret skrivs i Linear. Du behöver vara administratör där:

1. Under gruppens *Inställningar → Linear* väljer du *Anslut* vid agenten och skapar appen i Linear. Ge den agentens namn och bild, och slå på *Client credentials*.
2. Klistra in dess Client ID och Client secret.

Loriner frågar Linear efter nytt var femtonde sekund, eftersom en dator hemma inte har någon adress som Linear kan anropa. Den svarar alltså bara medan fönstret eller tjänsten är igång. Alla i ert Linear som kan delegera till agenten kan ge den arbete på din dator: låt den fråga innan den gör något.

## Webbläsaren

En agent har en egen webbläsare för sidor som kräver JavaScript, inloggning eller ett klick. Den behöver Chromium, Chrome, Brave eller Edge på datorn (inte som snap, som inte får läsa profilen), körs utan fönster och startas när den behövs. Jordgloben visar vad som finns på dess skärm. Med *Ta över* använder du den själv, för att logga in eller komma förbi något, och agenten väntar tills du lämnar tillbaka den.

- Den använder aldrig din egen webbläsares profil. Varje agent har en egen och samtalen delar på en; det du loggar in på finns kvar där.
- Den frågar innan den används, med varje steg i frågan. *Tillåt alltid*, eller växeln i agentens inställningar, gäller alla sidor, också dem där den är inloggad. Det som står på en sida kan försöka lura den.
- Ingen port öppnas: bara program som körs som du kommer åt den.
- En agent som svarar genom Claudes, Codex eller Googles program får webbläsaren när den växeln är på. Vanliga samtal med de programmen har bara det som programmet själv har.

`browser` i `config.toml` väljer program, eller `"off"`. En del sajter släpper inte in webbläsare utan fönster.

## Webbsökning

Claude, Codex och Googles program söker med sitt eget. För modeller med API-nyckel väljer du en tjänst under *Inställningar → Verktyg*: Brave Search, Tavily eller Exa med en nyckel, eller adressen till en [SearXNG](https://docs.searxng.org) som har `json` bland `search.formats`. Utan någon av dem saknar agenterna verktyget, men kan ändå hämta sidor. De frågar inte innan de söker, och det de söker efter skickas till tjänsten. `search` i `config.toml` väljer mellan flera, eller `"off"`.

## Gmail

Med [Himalaya](https://github.com/pimalaya/himalaya) kan agenterna söka, läsa och sortera din e-post, spara bilagor, skriva utkast och skicka. Så här ansluter du:

1. Öppna *Inställningar → E-post*. Saknas Himalaya 3 finns en knapp som visar och kör installationen.
2. Skapa ett [applösenord](https://myaccount.google.com/apppasswords) hos Google. Tvåstegsverifiering måste vara på, och en del konton från jobb och skola får inte skapa några.
3. Skriv adressen och applösenordet. Loriner loggar in innan något sparas.

Be sedan om det du vill, eller ge en agent en rutin, som ”var 30:e minut: gå igenom det olästa, skriv utkast till svar och berätta bara om det som är bråttom”.

- Agenten frågar innan den använder e-posten. *Tillåt alltid*, eller växeln i agentens inställningar, gäller att läsa, sortera och skriva utkast. Slänga är att flytta till papperskorgen.
- Innan ett brev skickas ser du hela, med de verkliga mottagarna. *Tillåt alltid* gäller en mottagare i taget och aldrig brev med bilagor. Läget *Helt själv* skickar utan att fråga.
- Det agenten läser skickas till den modell du har valt, och det som står i ett brev kan försöka lura den. Tänk efter innan samma agent får både läsa e-posten och vara på nätet utan att fråga.
- En agent som svarar genom Claudes, Codex eller Googles program får e-posten när växeln är på. Den kan inte vänta på ett svar, så brev till andra än dem du har lagt till blir utkast.

I terminalen: `loriner mail add ADRESS`. En annan server än Gmails, som tar emot ett lösenord, anges i `config.toml`:

```toml
[mail."jag@example.org"]
name = "Mitt Namn"
imap = "imaps://imap.example.org:993"
smtp = "smtps://smtp.example.org:465"
```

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

```bash
loriner run -c "Och hur testas det?"
```

`-c` fortsätter mappens senaste samtal, och `loriner find ORD` söker i alla. `loriner --help` visar resten. Svar på frågor om lov ges i terminalen; utan terminal nekas de, om inte `--mode` säger annat.

## Kortkommandon

| | |
|---|---|
| Enter / Skift+Enter | skicka / ny rad |
| Ctrl N | nytt samtal |
| Ctrl F | sök i alla samtal |
| `@` / `/` | en fil / en sparad prompt |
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
| `~/.local/share/loriner/keys.json` | API-nycklarna, Linears hemligheter och applösenorden, i klartext men läsbara bara för dig |
| `~/.config/loriner/prompts/`, `skills/` | dina egna promptar och färdigheter |
| `~/.local/share/loriner/sessions/` | samtalen |
| `~/.local/share/loriner/copies/` | samtalens egna arbetskopior |
| `~/.local/share/loriner/agents/` | agenterna: `agent.toml`, `memory.md`, `skills/`, `files/` och `browser/` för var och en |
| `~/.local/share/loriner/groups/` | grupperna med sina tavlor |
| `~/.local/share/loriner/browser/` | samtalens webbläsare |
| `~/.local/share/loriner/mail/` | Himalayas inställningar, utan lösenord |
| `~/.cache/loriner/downloads/`, `mail/` | det som webbläsarna har laddat ner, och sparade bilagor |

Nycklar läses också ur miljön (`DEEPSEEK_API_KEY` och så vidare). `AGENTS.md` eller `CLAUDE.md` i mappen följer med som instruktioner.

## Koden

`crates/core` är motorn utan fönster: leverantörer, protokoll, agentloop, verktyg, de andra programmens protokoll, de självständiga agenterna med grupper och Linear (`bots`), webbläsaren (`browser`) och e-posten (`mail`). `crates/app` är fönstret och kommandoraden. `tools/fake_llm.py` är en låtsasmodell att prova mot, utan nät och utan kostnad.

```bash
cargo test --workspace
```

Provet av webbläsaren behöver en Chromium, och gör inget utan en.

`vendor/iced_tiny_skia` är den del av COSMIC:s verktygslåda som ritar fönstret, gjord snabbare, och `vendor/sctk-adwaita` står i stället för en namnlist som aldrig visas. Vad som är ändrat står i deras README.

### Är den bra?

`tools/eval/run.py` ger riktiga modeller arton små uppgifter, som att hitta ett fel, byta namn på något i ett helt projekt eller få ut något ur en lång logg, och kontrollerar vad de gjorde. Deras kommandon körs i en låda (`bubblewrap`), och det kostar vad modellerna kostar. Två versioner kan jämföras:

```bash
python3 tools/eval/run.py -m deepseek/deepseek-v4.1-flash -o ny.jsonl
```

```bash
python3 tools/eval/run.py --show gammal.jsonl ny.jsonl
```

Motorn är gjord för starka modeller och överlåter arbetet åt dem. Den har en kort instruktion och nio verktyg, och ett till vardera för webbsökning, webbläsaren och e-posten, den rättar, kommenterar och påminner inte om något, och modellen har sista ordet. Det den ser till är:

- Dina filer och din dator: vad som kräver ditt ja, och att en fil inte skrivs över oläst.
- Att varje leverantör får samtalet på det sätt den vill ha det.
- Plats: blir samtalet för långt försvinner gamla stora resultat först, och först därefter sammanfattas det.

Motorns fart, utan modell:

```bash
cargo run --release -p loriner-core --example speed
```

En ny version: höj versionen i `Cargo.toml` och berätta vad som är nytt i `docs/releases/vX.Y.Z.md`. När båda är ihopslagna till `main` byggs och publiceras `.deb`-filen.

Licens: MIT.
