# Gunwale 1.0-b9.1 — Keel (Open Sea)

**Gunwale 1.0-b9.1** fixes problems reported with 1.0-b9, and adds one thing: a tab can be kept from sleeping.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.9.1`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

- **Keep a tab awake:** right-click a tab and choose *Don’t let this tab sleep*. The Memory Saver leaves it alone, and a small mark shows it. A shortcut can be set in Settings.
- **Extensions:** the Chrome Web Store and Edge Add-ons buttons in Settings open their store now. Large extensions such as Keeper can be installed. An extension whose panel stayed empty in 1.0-b9 has to be added again.
- **Videos on Linux:** YouTube and MP4 need a codec package that most distributions don’t install. The `.deb` brings it; the other copies name it and give the command. On a Raspberry Pi 4, websites use the graphics card now: YouTube plays there, where it crashed the page or stood almost still.
- **Full screen and window on Linux:** with the tabs in a sidebar, a page takes clicks again after a full screen. The window can be resized by its edges with the mouse, and the pointer over the bar of a Split View keeps its arrows.
- **Also fixed:** the icon style you choose reaches the shortcuts and the taskbar of Windows, the first setup opens in the language of your system, folders are no longer missing or there twice on the bookmarks bar, and a click outside closes the right-click menu.

One by one:

- **Icon style on Windows:** the shortcuts and the taskbar follow the style you choose, and choosing one no longer freezes Gunwale.
- **First setup:** it opens in the language of your system when that is one of the six of Gunwale, and in English otherwise. Settings that exist keep their language.
- **Bookmarks bar:** folders sometimes didn’t show until the bar was drawn again. Importing from two browsers that both have a folder with the same name made it twice; now it is one. A folder that an older version imported twice stays as it is: delete the one you don’t want.
- **Blocker lists:** a server has several addresses. When the system or a firewall refused the first one, the download ended with “permission denied”. On a network where IPv6 gives no answer, the time was often over before IPv4 had its turn. Now the next address is tried, also for updates, site icons and downloads.
- **Protections in frames (Linux and macOS):** your protections and the blocker of video ads didn’t reach frames of other sites.
- **Local sites on macOS:** `http://name.localhost` opens.
- **Sites that refused Gunwale on macOS:** the engine doesn’t tell sites its version there, so Microsoft Teams said “unsupported browser” and WhatsApp often did too. Now they hear it.

## Downloads

### Windows (x64)
> **Requirement:** Windows 10 or 11 with the Microsoft Edge WebView2 Runtime (preinstalled on Windows 11).

| File | Description |
|------|-------------|
| `gunwale-v1.0.0-beta.9.1-windows-x64-setup.exe` | **Installer (recommended)** — per-user by default (no admin required), optional Default Browser registration. |
| `gunwale-v1.0.0-beta.9.1-windows-x64-portable.zip` | Portable archive — extract anywhere and run `gunwale.exe`. |
| `gunwale-v1.0.0-beta.9.1-windows-x64.exe` | Standalone release executable. |

### Linux (x86_64)
> **Requirement:** WebKitGTK 4.1 and OpenSSL 3. The `.deb` installs them; for the other files, [one command for your system](https://github.com/Hansolox80/gunwale#what-linux-needs) does.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.9.1_amd64.deb` | Debian / Ubuntu package (`sudo apt install ./gunwale_1.0.0-beta.9.1_amd64.deb`). |
| `Gunwale-v1.0.0-beta.9.1-linux-x86_64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.9.1-linux-x86_64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.9.1-linux-x86_64` | Standalone release binary. |

### Linux (ARM64)
> **Requirement:** the same as above, on Ubuntu 24.04, Debian 13 or a system as new as those.

| File | Description |
|------|-------------|
| `gunwale_1.0.0-beta.9.1_arm64.deb` | Debian / Ubuntu package. |
| `Gunwale-v1.0.0-beta.9.1-linux-aarch64.AppImage` | Portable AppImage (`chmod +x` and run). |
| `gunwale-v1.0.0-beta.9.1-linux-aarch64.tar.gz` | Tarball with binary, `.desktop` entry, icons, and docs. |
| `gunwale-v1.0.0-beta.9.1-linux-aarch64` | Standalone release binary. |

### macOS
> **Requirement:** macOS 11 or newer.

| File | Architecture | Description |
|------|--------------|-------------|
| `Gunwale-v1.0.0-beta.9.1-macos-arm64.dmg` | Apple Silicon | Disk image installer. |
| `Gunwale-v1.0.0-beta.9.1-macos-arm64.zip` | Apple Silicon | Zipped `.app` bundle. |
| `Gunwale-v1.0.0-beta.9.1-macos-x86_64.dmg` | Intel | Disk image installer. |
| `Gunwale-v1.0.0-beta.9.1-macos-x86_64.zip` | Intel | Zipped `.app` bundle. |

---

## Verify Your Download

The files of this release have **no commercial signature**. The copy in the [Microsoft Store](https://apps.microsoft.com/detail/9ncj4p9cd14q) is signed by Microsoft. For the files here, two checks tell you that a file is ours and arrived whole.

**Where it was built** ([GitHub CLI](https://cli.github.com), signed in):

```sh
gh attestation verify gunwale-v1.0.0-beta.9.1-windows-x64-setup.exe --repo Hansolox80/gunwale
```

**That it arrived whole**, with `SHA256SUMS.txt` in the same folder:

```sh
# Linux
sha256sum -c SHA256SUMS.txt --ignore-missing
# macOS
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

```powershell
# Windows (PowerShell): compare with the line of the file in SHA256SUMS.txt
Get-FileHash -Algorithm SHA256 .\gunwale-v1.0.0-beta.9.1-windows-x64-setup.exe
```

### Install Warnings on First Run
- **Windows SmartScreen:** *Windows protected your PC* → **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS Gatekeeper:** move the app to Applications and run `xattr -cr /Applications/Gunwale.app` once.

---

## Known Beta Limitations
- The right-click menu that stayed open was reported on Windows 11. We closed the way we found for it to happen, but could not reproduce how it happened there.
- Choosing an icon style was reported to freeze the whole computer too. We reproduced and fixed the freeze of Gunwale, not that of the computer.
- Video with ghosting and slow scrolling was reported on Linux with Intel graphics. We could not reproduce it, and it is not fixed.
- On a Raspberry Pi 4, a video uses one and a half to two of its four cores, and a very long page can show white for a moment when you scroll it fast. One open site takes some 24 MB more than before; ten took less.
- Tampermonkey installs on Windows but can’t run scripts: the web engine gives no way to allow it.
- On Linux, sites can’t use a private file system (OPFS) or WebGPU.
- A striped or garbled video picture was reported. We could not reproduce it, we don't know the cause, and we don't claim it is fixed.
- Installers and binaries have no commercial signature, so Windows SmartScreen, macOS Gatekeeper or an antivirus may show a warning.
- Nothing here was tried by hand on a Mac: macOS builds pass compilation, lint and automated tests, and remain the least tested. That includes updates there.
- On macOS, WebKit has no way to send the Global Privacy Control and Do Not Track headers, and the vault key is kept in a protected file.
- On Linux computers with ARM64, *Update and restart* isn't there yet: download the new version from the release page.
- On Linux, films with copy protection (Netflix, Disney+, Prime Video) don't play: the web engine of the distributions has no Widevine.
- Google can refuse the sign-in of an account in browsers built on WebView2, whatever they do: see [Common questions](https://github.com/Hansolox80/gunwale#common-questions).
- On Linux, downloads use one connection and cannot be paused unless you retry them or use *Ask where to save*.
- Pasting a long text copied from a web page can take a few seconds in rich editors such as Gemini, and a whole article can hold the tab for much longer: the editor works through the formatting that comes with the text. On Windows it took no longer than in Microsoft Edge in our tests; on Linux it takes longer than on Windows. Plain text is much faster, for example after passing it through Notepad.
- On Windows keyboards with `AltGr`, such as US-International, `Ctrl+Alt+S` types a letter. Use `Alt+Shift+S` for Split View there.
- A plain `window.open(url)` opens as a tab without `window.opener`; popups with a size and sign-in windows keep it.

---

## Thanks

To [@FireDev0](https://github.com/FireDev0) for reporting the store buttons ([#130](https://github.com/Hansolox80/gunwale/issues/130)) and to [@vinescent](https://github.com/vinescent), who found the same cause and proposed a fix ([#133](https://github.com/Hansolox80/gunwale/pull/133)), to [@rlatksk](https://github.com/rlatksk) for the bookmarks bar ([#111](https://github.com/Hansolox80/gunwale/issues/111)), to [@rajdeephaldar066-cyber](https://github.com/rajdeephaldar066-cyber) for the full screen on Linux ([#89](https://github.com/Hansolox80/gunwale/issues/89)), to [@muhd-k](https://github.com/muhd-k) for two reports from macOS ([#144](https://github.com/Hansolox80/gunwale/issues/144), [#145](https://github.com/Hansolox80/gunwale/issues/145)), and to Haliguen for the report of the right-click menu.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b9.1** corrige problemas relatados na 1.0-b9 e traz uma coisa nova: dá para impedir uma aba de dormir.

- **Aba sem dormir:** clique com o botão direito na aba e escolha *Não deixar esta aba dormir*. O Memory Saver a deixa em paz, e uma marca pequena mostra isso.
- **Extensões:** os botões da Chrome Web Store e do Edge Add-ons nas Configurações agora abrem a loja. Extensões grandes, como a Keeper, já instalam. Uma extensão cujo painel ficava vazio na 1.0-b9 precisa ser adicionada de novo.
- **Vídeos no Linux:** YouTube e MP4 precisam de um pacote de codec que quase nenhuma distribuição instala. O .deb já traz; as outras cópias dizem o nome e o comando. Num Raspberry Pi 4, os sites agora usam a placa de vídeo, e o YouTube toca onde antes derrubava a página ou ficava quase parado.
- **Tela cheia e janela no Linux:** com as abas na barra lateral, a página volta a receber cliques depois da tela cheia. A janela muda de tamanho pelas bordas com o mouse.
- **Também corrigidos:** o ícone escolhido chega aos atalhos e à barra de tarefas do Windows sem travar o Gunwale, a configuração inicial abre no idioma do sistema, as pastas não somem nem se repetem na barra de favoritos e um clique fora fecha o menu do botão direito.
-->

<!-- fr
**Gunwale 1.0-b9.1** corrige des problèmes signalés avec la 1.0-b9 et ajoute une chose : on peut empêcher un onglet de se mettre en veille.

- **Onglet gardé éveillé:** faites un clic droit sur l’onglet et choisissez d’empêcher sa mise en veille. L’économiseur de mémoire le laisse tranquille, et une petite marque le montre.
- **Extensions:** les boutons du Chrome Web Store et d’Edge Add-ons dans les Paramètres ouvrent maintenant la boutique. Les grandes extensions comme Keeper s’installent. Une extension dont le panneau restait vide dans la 1.0-b9 doit être ajoutée à nouveau.
- **Vidéos sous Linux:** YouTube et les MP4 ont besoin d’un paquet de codecs que la plupart des distributions n’installent pas. Le .deb l’apporte ; les autres copies le nomment et donnent la commande. Sur un Raspberry Pi 4, les sites utilisent maintenant la carte graphique : YouTube y fonctionne, alors qu’il faisait planter la page ou restait presque figé.
- **Plein écran et fenêtre sous Linux:** avec les onglets dans la barre latérale, la page reçoit de nouveau les clics après un plein écran. La fenêtre se redimensionne par ses bords avec la souris.
- **Aussi corrigés:** l’icône choisie atteint les raccourcis et la barre des tâches de Windows sans figer Gunwale, la première configuration s’ouvre dans la langue du système, les dossiers ne manquent plus et ne sont plus en double dans la barre de favoris, et un clic à côté ferme le menu du clic droit.
-->

<!-- ru
**Gunwale 1.0-b9.1** исправляет ошибки, о которых сообщили в 1.0-b9, и добавляет одно: вкладке можно запретить засыпать.

- **Вкладка без сна:** нажмите на вкладку правой кнопкой и запретите ей засыпать. Экономия памяти её не трогает, а маленькая метка это показывает.
- **Расширения:** кнопки Chrome Web Store и Edge Add-ons в настройках теперь открывают магазин. Большие расширения, такие как Keeper, устанавливаются. Расширение с пустой панелью в 1.0-b9 нужно добавить заново.
- **Видео в Linux:** YouTube и MP4 нужен пакет кодеков, который большинство дистрибутивов не ставит. В .deb он уже есть; остальные копии называют его и дают команду. На Raspberry Pi 4 сайты теперь используют видеокарту: YouTube там работает, а раньше ронял страницу или почти стоял на месте.
- **Полный экран и окно в Linux:** когда вкладки на боковой панели, страница снова принимает щелчки после полного экрана. Размер окна меняется мышью за края.
- **Также исправлено:** выбранный значок доходит до ярлыков и панели задач Windows и не подвешивает Gunwale, первая настройка открывается на языке системы, папки на панели закладок не пропадают и не повторяются, а щелчок мимо закрывает меню правой кнопки.
-->

<!-- tr
**Gunwale 1.0-b9.1**, 1.0-b9 ile bildirilen sorunları düzeltiyor ve bir şey ekliyor: bir sekmenin uyuması engellenebiliyor.

- **Uyumayan sekme:** sekmeye sağ tıklayıp uyumasını engelleyin. Bellek Tasarrufu ona dokunmaz, küçük bir işaret de bunu gösterir.
- **Uzantılar:** Ayarlar’daki Chrome Web Store ve Edge Add-ons düğmeleri artık mağazayı açıyor. Keeper gibi büyük uzantılar kurulabiliyor. 1.0-b9’da paneli boş kalan bir uzantıyı yeniden eklemek gerekir.
- **Linux’ta videolar:** YouTube ve MP4, çoğu dağıtımın kurmadığı bir codec paketi ister. .deb onu getirir; diğer kopyalar adını ve komutunu söyler. Raspberry Pi 4’te siteler artık ekran kartını kullanıyor: sayfayı çökerten ya da neredeyse duran YouTube orada artık oynuyor.
- **Linux’ta tam ekran ve pencere:** sekmeler kenar çubuğundayken sayfa, tam ekrandan sonra yeniden tıklama alıyor. Pencere, kenarlarından fareyle boyutlandırılabiliyor.
- **Ayrıca düzeltildi:** seçtiğiniz simge Gunwale’i dondurmadan Windows kısayollarına ve görev çubuğuna ulaşıyor, ilk kurulum sistemin dilinde açılıyor, yer imleri çubuğunda klasörler kaybolmuyor ve iki kez görünmüyor, dışarı tıklamak sağ tık menüsünü kapatıyor.
-->

<!-- hi
**Gunwale 1.0-b9.1** 1.0-b9 में बताई गई समस्याएँ ठीक करता है और एक चीज़ जोड़ता है: किसी टैब को सोने से रोका जा सकता है।

- **जागता टैब:** टैब पर राइट-क्लिक करके उसे सोने से रोकें। Memory Saver उसे नहीं छेड़ता, और एक छोटा निशान यह दिखाता है।
- **एक्सटेंशन:** सेटिंग्स में Chrome Web Store और Edge Add-ons के बटन अब स्टोर खोलते हैं। Keeper जैसे बड़े एक्सटेंशन इंस्टॉल हो जाते हैं। 1.0-b9 में जिस एक्सटेंशन का पैनल खाली रहता था, उसे दोबारा जोड़ना होगा।
- **Linux पर वीडियो:** YouTube और MP4 को एक कोडेक पैकेज चाहिए जो ज़्यादातर सिस्टम खुद इंस्टॉल नहीं करते। .deb उसे साथ लाता है; बाकी प्रतियाँ उसका नाम और कमांड बताती हैं। Raspberry Pi 4 पर साइटें अब ग्राफ़िक्स कार्ड इस्तेमाल करती हैं: YouTube वहाँ चलता है, जहाँ पहले पेज क्रैश होता था या वीडियो लगभग रुका रहता था।
- **Linux पर फ़ुल स्क्रीन और विंडो:** टैब साइडबार में हों तो फ़ुल स्क्रीन के बाद पेज फिर से क्लिक लेता है। विंडो का आकार उसके किनारों से माउस द्वारा बदला जा सकता है।
- **यह भी ठीक हुआ:** चुना हुआ आइकन Gunwale को अटकाए बिना Windows के शॉर्टकट और टास्कबार तक पहुँचता है, पहली सेटअप सिस्टम की भाषा में खुलती है, बुकमार्क बार में फ़ोल्डर न गायब होते हैं न दो बार दिखते हैं, और बाहर क्लिक करने पर राइट-क्लिक मेन्यू बंद हो जाता है।
-->
