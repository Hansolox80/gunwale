# Gunwale 1.0-b9.1 — Keel (Open Sea)

**Gunwale 1.0-b9.1** fixes problems reported with 1.0-b9, and adds one thing: a tab can be kept from sleeping.

> **Channel:** **Open Sea** (`Pre-release`) · **Codename:** **Keel** · **Technical SemVer:** `1.0.0-beta.9.1`. Feedback and bug reports are very welcome in [Issues](https://github.com/Hansolox80/gunwale/issues).

---

## Highlights

- **Keep a tab awake:** right-click a tab and choose *Don’t let this tab sleep*. The Memory Saver leaves it alone, and a small mark shows it. A shortcut can be set in Settings.
- **Extensions:** the Chrome Web Store and Edge Add-ons buttons in Settings open their store now. Large extensions such as Keeper can be installed. An extension whose panel stayed empty in 1.0-b9 has to be added again.
- **Videos on Linux:** YouTube and MP4 need a codec package that most distributions don’t install. The `.deb` brings it; the other copies name it and give the command. Where the graphics card can’t be used, as on a Raspberry Pi 4 we tried, YouTube no longer crashes the page.
- **Icon style on Windows:** the shortcuts and the taskbar follow the style you choose, and choosing one no longer freezes Gunwale.
- **Also fixed:** folders that sometimes didn’t show on the bookmarks bar, a right-click menu that a click outside could not close, and on Linux and macOS the protections that didn’t reach frames of other sites.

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

To [@FireDev0](https://github.com/FireDev0) for reporting the store buttons ([#130](https://github.com/Hansolox80/gunwale/issues/130)) and to [@vinescent](https://github.com/vinescent), who found the same cause and proposed a fix ([#133](https://github.com/Hansolox80/gunwale/pull/133)), to [@rlatksk](https://github.com/rlatksk) for the bookmarks bar ([#111](https://github.com/Hansolox80/gunwale/issues/111)), and to Haliguen for the report of the right-click menu.

---

**License:** MIT · **Repository:** https://github.com/Hansolox80/gunwale

<!-- pt-BR
**Gunwale 1.0-b9.1** corrige problemas relatados na 1.0-b9 e traz uma coisa nova: dá para impedir uma aba de dormir.

- **Aba sem dormir:** clique com o botão direito na aba e escolha *Não deixar esta aba dormir*. O Memory Saver a deixa em paz, e uma marca pequena mostra isso.
- **Extensões:** os botões da Chrome Web Store e do Edge Add-ons nas Configurações agora abrem a loja. Extensões grandes, como a Keeper, já instalam. Uma extensão cujo painel ficava vazio na 1.0-b9 precisa ser adicionada de novo.
- **Vídeos no Linux:** YouTube e MP4 precisam de um pacote de codec que quase nenhuma distribuição instala. O .deb já traz; as outras cópias dizem o nome e o comando. Onde a placa de vídeo não pode ser usada, como num Raspberry Pi 4 que testamos, o YouTube não derruba mais a página.
- **Ícone no Windows:** os atalhos e a barra de tarefas acompanham o estilo escolhido, e escolher um não trava mais o Gunwale.
- **Também corrigidos:** pastas que às vezes não apareciam na barra de favoritos, um menu do botão direito que não fechava com clique fora e, no Linux e no macOS, proteções que não chegavam a quadros de outros sites.
-->

<!-- fr
**Gunwale 1.0-b9.1** corrige des problèmes signalés avec la 1.0-b9 et ajoute une chose : on peut empêcher un onglet de se mettre en veille.

- **Onglet gardé éveillé:** faites un clic droit sur l’onglet et choisissez d’empêcher sa mise en veille. L’économiseur de mémoire le laisse tranquille, et une petite marque le montre.
- **Extensions:** les boutons du Chrome Web Store et d’Edge Add-ons dans les Paramètres ouvrent maintenant la boutique. Les grandes extensions comme Keeper s’installent. Une extension dont le panneau restait vide dans la 1.0-b9 doit être ajoutée à nouveau.
- **Vidéos sous Linux:** YouTube et les MP4 ont besoin d’un paquet de codecs que la plupart des distributions n’installent pas. Le .deb l’apporte ; les autres copies le nomment et donnent la commande. Là où la carte graphique ne peut pas servir, comme sur un Raspberry Pi 4 que nous avons essayé, YouTube ne fait plus planter la page.
- **Icône sous Windows:** les raccourcis et la barre des tâches suivent le style choisi, et le choisir ne fige plus Gunwale.
- **Aussi corrigés:** des dossiers qui parfois n’apparaissaient pas dans la barre de favoris, un menu du clic droit qu’un clic à côté ne fermait pas et, sous Linux et macOS, les protections qui n’atteignaient pas les cadres d’autres sites.
-->

<!-- ru
**Gunwale 1.0-b9.1** исправляет ошибки, о которых сообщили в 1.0-b9, и добавляет одно: вкладке можно запретить засыпать.

- **Вкладка без сна:** нажмите на вкладку правой кнопкой и запретите ей засыпать. Экономия памяти её не трогает, а маленькая метка это показывает.
- **Расширения:** кнопки Chrome Web Store и Edge Add-ons в настройках теперь открывают магазин. Большие расширения, такие как Keeper, устанавливаются. Расширение с пустой панелью в 1.0-b9 нужно добавить заново.
- **Видео в Linux:** YouTube и MP4 нужен пакет кодеков, который большинство дистрибутивов не ставит. В .deb он уже есть; остальные копии называют его и дают команду. Там, где видеокарту использовать нельзя, как на проверенном нами Raspberry Pi 4, YouTube больше не роняет страницу.
- **Значок в Windows:** ярлыки и панель задач следуют выбранному стилю, а выбор стиля больше не подвешивает Gunwale.
- **Также исправлено:** папки, которые иногда не появлялись на панели закладок, меню правой кнопки, которое не закрывалось щелчком мимо, и в Linux и macOS защита, не доходившая до фреймов других сайтов.
-->

<!-- tr
**Gunwale 1.0-b9.1**, 1.0-b9 ile bildirilen sorunları düzeltiyor ve bir şey ekliyor: bir sekmenin uyuması engellenebiliyor.

- **Uyumayan sekme:** sekmeye sağ tıklayıp uyumasını engelleyin. Bellek Tasarrufu ona dokunmaz, küçük bir işaret de bunu gösterir.
- **Uzantılar:** Ayarlar’daki Chrome Web Store ve Edge Add-ons düğmeleri artık mağazayı açıyor. Keeper gibi büyük uzantılar kurulabiliyor. 1.0-b9’da paneli boş kalan bir uzantıyı yeniden eklemek gerekir.
- **Linux’ta videolar:** YouTube ve MP4, çoğu dağıtımın kurmadığı bir codec paketi ister. .deb onu getirir; diğer kopyalar adını ve komutunu söyler. Ekran kartının kullanılamadığı yerlerde, denediğimiz bir Raspberry Pi 4’te olduğu gibi, YouTube artık sayfayı çökertmiyor.
- **Windows’ta simge:** kısayollar ve görev çubuğu seçtiğiniz stili izliyor, stil seçmek artık Gunwale’i dondurmuyor.
- **Ayrıca düzeltildi:** yer imleri çubuğunda bazen görünmeyen klasörler, dışarı tıklayınca kapanmayan sağ tık menüsü ve Linux ile macOS’ta başka sitelerin çerçevelerine ulaşmayan korumalar.
-->

<!-- hi
**Gunwale 1.0-b9.1** 1.0-b9 में बताई गई समस्याएँ ठीक करता है और एक चीज़ जोड़ता है: किसी टैब को सोने से रोका जा सकता है।

- **जागता टैब:** टैब पर राइट-क्लिक करके उसे सोने से रोकें। Memory Saver उसे नहीं छेड़ता, और एक छोटा निशान यह दिखाता है।
- **एक्सटेंशन:** सेटिंग्स में Chrome Web Store और Edge Add-ons के बटन अब स्टोर खोलते हैं। Keeper जैसे बड़े एक्सटेंशन इंस्टॉल हो जाते हैं। 1.0-b9 में जिस एक्सटेंशन का पैनल खाली रहता था, उसे दोबारा जोड़ना होगा।
- **Linux पर वीडियो:** YouTube और MP4 को एक कोडेक पैकेज चाहिए जो ज़्यादातर सिस्टम खुद इंस्टॉल नहीं करते। .deb उसे साथ लाता है; बाकी प्रतियाँ उसका नाम और कमांड बताती हैं। जहाँ ग्राफ़िक्स कार्ड इस्तेमाल नहीं हो सकता, जैसे हमारे आज़माए Raspberry Pi 4 पर, वहाँ YouTube अब पेज क्रैश नहीं करता।
- **Windows पर आइकन:** शॉर्टकट और टास्कबार चुनी हुई शैली अपनाते हैं, और शैली चुनने पर Gunwale अब नहीं अटकता।
- **यह भी ठीक हुआ:** बुकमार्क बार में कभी-कभी न दिखने वाले फ़ोल्डर, बाहर क्लिक से बंद न होने वाला राइट-क्लिक मेन्यू, और Linux व macOS पर दूसरी साइटों के फ़्रेम तक न पहुँचने वाली सुरक्षा।
-->
