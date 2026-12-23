# Handoff: TestFlight-setup voor de Splitscreen Club iOS-app

## Doel

De Splitscreen Club player-app (Flutter, `ontola/gamepad-party`, map `mobile/`) moet bij elke push naar `main` automatisch als iOS-build in TestFlight verschijnen. De CI-kant is al klaar; wat ontbreekt is de eenmalige setup in het Apple-account en drie GitHub-secrets.

## Wat er al is (niet aanpassen tenzij het faalt)

- `.github/workflows/mobile.yml`, job `ios` (runner `xcode-27` met Xcode 27.1, want Apple eist vanaf april 2027 de iOS 27 SDK; alleen op `main` en `workflow_dispatch`).
  - Zonder secrets: `flutter build ios --release --no-codesign` (alleen compilecheck).
  - Met secrets: `mobile/ios/testflight.py prepare` zoekt via de App Store Connect API het vaste Apple Distribution-certificaat (de sleutel wordt afgeleid van de API-sleutel, en andere apps met dezelfde API-sleutel delen het) en maakt per run een `IOS_APP_STORE`-profiel ("GameNight CI <run id>"), registreert de bundle ID als die nog niet bestaat, schrijft `ios/Flutter/Signing.xcconfig` en `ExportOptions.plist`, dan `flutter build ipa`, upload met `xcrun altool --upload-app`, en `testflight.py cleanup` verwijdert het profiel. CI trekt nooit uit zichzelf een certificaat in.
- Bundle ID: `io.ontola.gamenight`. Buildnummer = `github.run_number` (zelfde als de Android-APK). Versie komt uit `mobile/pubspec.yaml` (`0.1.0`).
- `Info.plist` heeft `ITSAppUsesNonExemptEncryption = false`, dus geen exportcompliance-vraag per build.
- Uitleg staat ook in `mobile/README.md`, sectie "iOS and TestFlight".

## Taken

1. **Bundle ID registreren** (als die nog niet bestaat): developer.apple.com → Certificates, Identifiers & Profiles → Identifiers → + → App IDs → App → description `GameNight`, explicit bundle ID `io.ontola.gamenight`. Geen extra capabilities nodig.
2. **App-record aanmaken** in App Store Connect → Apps → + → New App: platform iOS, naam `GameNight` (of een vrije variant als die bezet is), primaire taal Engels, bundle ID `io.ontola.gamenight`, SKU `gamenight`, volledige toegang. De API kan dit record niet zelf aanmaken, dus dit moet handmatig.
3. **API-sleutel maken**: App Store Connect → Users and Access → Integrations → App Store Connect API → Team Keys → + . Naam `GameNight CI`, rol **Admin** (nodig om certificaten en profielen aan te maken). Download het `.p8`-bestand (kan maar één keer). Noteer de **Key ID** en de **Issuer ID** (staat boven de lijst).
4. **GitHub-secrets zetten** in `ontola/gamepad-party` (Settings → Secrets and variables → Actions → New repository secret), of met de CLI:
   - `APP_STORE_CONNECT_KEY_ID` = de Key ID
   - `APP_STORE_CONNECT_ISSUER_ID` = de Issuer ID
   - `APP_STORE_CONNECT_PRIVATE_KEY` = de volledige inhoud van het `.p8`-bestand, inclusief de `-----BEGIN PRIVATE KEY-----`- en `END`-regels

   ```sh
   gh secret set APP_STORE_CONNECT_KEY_ID -R ontola/gamepad-party --body "<KEY_ID>"
   gh secret set APP_STORE_CONNECT_ISSUER_ID -R ontola/gamepad-party --body "<ISSUER_ID>"
   gh secret set APP_STORE_CONNECT_PRIVATE_KEY -R ontola/gamepad-party < AuthKey_<KEY_ID>.p8
   ```
   Zet de `.p8` daarna nergens anders neer (niet committen, niet in chat plakken).
5. **Build starten**: Actions → "Mobile app" → Run workflow op `main` (of `gh workflow run mobile.yml -R ontola/gamepad-party --ref main`). Kijk naar de job `ios`.
6. **Interne testgroep**: App Store Connect → de app → TestFlight → Internal Testing → + → groep `GameNight`, zet "Enable automatic distribution" aan en voeg Joep (joep@ontola.io) toe. Na verwerking (meestal 5 tot 30 minuten) staat de build in de TestFlight-app op de iPhone.

## Bekende risico's en wat te doen

- **"There is a problem with the request entity ... maximum number of certificates"** bij `prepare`: het team heeft al te veel Apple Distribution-certificaten. De joblog toont welke er zijn. Trek er alleen een in als zeker is dat geen enkele app het gebruikt, want het maximum en de certificaten zijn van het hele team.
- **401/403 van de API**: sleutel heeft niet de rol Admin, of `APP_STORE_CONNECT_PRIVATE_KEY` mist de BEGIN/END-regels of regeleindes.
- **Upload faalt met "No suitable application records were found"**: stap 2 (app-record) ontbreekt of de bundle ID wijkt af.
- **Upload faalt omdat buildnummer al bestaat**: start de workflow opnieuw (nieuw run number).
- **Signing-fout tijdens `flutter build ipa`** (bijv. pods die een profiel krijgen, of `security import` die de p12 weigert): het signing-mechanisme zit in `mobile/ios/testflight.py` en `mobile/ios/Flutter/Release.xcconfig` (die `#include? "Signing.xcconfig"` doet, zodat alleen het Runner-target gesigneerd wordt). Fix daar, push direct naar `main` (dit project gebruikt geen PR's).
- Een nieuwe API-sleutel of een andere versie van `pycryptodome` (vastgezet in `mobile/ios/testflight-requirements.txt`) geeft een nieuw certificaat.

## Niet in scope

- Universal links (sign-in-link uit de e-mail opent nu Safari, de code plakken in de app werkt wel). Kan later met Associated Domains en een `apple-app-site-association` op splitscreen.club.
- App Store-publicatie; alleen TestFlight.

## Klaar wanneer

De `ios`-job van "Mobile app" is groen op `main` met de stap "Upload to TestFlight", en de build is te installeren via de TestFlight-app.

## Crash van een tester

Start de workflow "iOS crashes" (Actions, met de hand). Die toont de laatste crashrapporten die testers via TestFlight deelden: toestel, iOS-versie, build en stack, zonder wie het was (de logs zijn openbaar). De opmerking van de tester staat in App Store Connect → TestFlight → Crashes.

De job `ios` start de app eerst in de simulator (`mobile/ios/simulator_smoke.py`) en uploadt niets als hij daar stopt of alleen het lege startscherm toont.
