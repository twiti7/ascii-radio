# Skrypty WinGet dla `twiti7.ascii-radio`

Ten folder zawiera gotowy manifest WinGet oraz dwa skrypty `.bat` do publikacji i aktualizacji pakietu `twiti7.ascii-radio` w repozytorium `microsoft/winget-pkgs`.

## Wymagania

- Konto **GitHub** (przy pierwszym wysyłaniu Pull Requesta narzędzie `wingetcreate` poprosi o logowanie OAuth w przeglądarce).
- Opublikowane wydanie na **GitHub Releases** zawierające archiwum `ascii-radio-<wersja>-x86_64-pc-windows-msvc.zip`.
- Narzędzie `Microsoft.WingetCreate` — jeśli go brakuje, oba skrypty zainstalują je automatycznie przez `winget`.

## 1. Pierwsze wydanie (`winget-nowy-pakiet.bat`)

Uruchamiany **raz** w celu dodania nowej paczki (`0.1.2`) do `microsoft/winget-pkgs`:

1. Weryfikuje gotowy manifest z folderu `manifests\t\twiti7\ascii-radio\0.1.2\` poleceniem `winget validate`.
2. Wysyła Pull Request do `microsoft/winget-pkgs` przez `wingetcreate submit`.

Opcjonalnie można przekazać inną ścieżkę do manifestu jako argument:

```bat
winget-nowy-pakiet.bat "sciezka\do\folderu\manifestu"
```

## 2. Kolejne aktualizacje (`winget-aktualizuj.bat`)

Uruchamiany przy każdej kolejnej wersji aplikacji (np. `0.1.3`), **po** opublikowaniu nowego taga `vX.Y.Z` na GitHub Releases i **po** zaakceptowaniu pierwszego PR w `microsoft/winget-pkgs`.

Możesz uruchomić skrypt dwuklikiem (zapyta o numer wersji) albo z linii poleceń:

```bat
winget-aktualizuj.bat 0.1.3
```

Skrypt automatycznie:
- usuwa ewentualny prefiks `v` (np. `v0.1.3` -> `0.1.3`),
- podstawia `{VERSION}` do URL paczki (`ascii-radio-{VERSION}-x86_64-pc-windows-msvc.zip`) oraz `ReleaseNotesUrl`,
- pobiera nowe archiwum, wylicza `SHA256`, zapisuje zaktualizowany manifest w `manifests\` i wysyła Pull Request (`wingetcreate update ... -s`).

## Lokalny test instalacji (opcjonalnie)

Aby sprawdzić manifest lokalnie przed wysłaniem Pull Requesta:

```powershell
winget settings --enable LocalManifestFiles
winget validate --manifest "manifests\t\twiti7\ascii-radio\0.1.2"
winget install --manifest "manifests\t\twiti7\ascii-radio\0.1.2"
```

## Instalacja przez użytkowników

Po zaakceptowaniu Pull Requesta w `microsoft/winget-pkgs` użytkownicy mogą instalować i aktualizować program poleceniami:

```powershell
winget install twiti7.ascii-radio
winget upgrade twiti7.ascii-radio
```
