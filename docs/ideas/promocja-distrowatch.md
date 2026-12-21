# Pomysł: Jantar na DistroWatch (promocja)

> Status: **pomysł**, do podjęcia w wolnym czasie.
> Ustalenia z rozmowy z 2026-12-21.

## Cel

Zgłosić obraz live Jantara do [DistroWatch](https://distrowatch.com) jako dystrybucję
opartą na Debianie 13 z pulpitem Jantar, żeby dotrzeć do szerszej grupy użytkowników.

## Wymagania DistroWatch (z ich FAQ)

- Projekt jest utrzymywany i ma własną stronę WWW.
- Ma dokumentację i kanał wsparcia (forum lub lista mailingowa).
- Ma plik ISO lub IMG do pobrania.
- Ma stabilne wydanie, bo projektów bez niego zwykle nie dodają.
- Obraz musi się u nich uruchomić.
- Nazwa nie może być zbyt podobna do już wpisanych projektów i nie może zawierać
  „Debian” ani „Ubuntu” bez zgody właściciela znaku.
- Nie przyjmują respinów, które dodają tylko materiały promocyjne. Jantar ma własny
  pulpit, więc to go nie dotyczy, ale warto to podkreślić w zgłoszeniu.
- Zgłoszenie najpierw trafia na listę oczekujących, zwykle na około rok. O kolejności
  oceny decydują głosy czytelników (przycisk „Recommend”).

Formularz: <https://distrowatch.com/dwres.php?resource=submit>

## Co już jest

- Strona <https://spidero.github.io/jantar/> po angielsku, z dokumentacją, zrzutami
  ekranu, changelogiem i linkiem do ISO. Jako strona projektu wystarcza.
- ISO budowane przez live-build (`tools/live.sh`, konfiguracja w `dist/live`) na
  bazie Debiana 13, z Jantarem z podpisanego repo apt i Firefoksem z repo Mozilli.
- Instalator Calamares z brandingiem Jantar: LUKS, GRUB dla BIOS i UEFI, shim pod
  Secure Boot.
- Kompletny system: firmware, PipeWire, NetworkManager, Bluetooth, SDDM z motywem,
  Firefox, Thunar, Mousepad, Ristretto.
- Automatyczne wydania (`.github/workflows/live.yml`): podpisana suma SHA-256
  i aktualizacja linku na stronie.
- Testy obrazu w QEMU (`tools/live.sh test`) w trybach BIOS, UEFI i persistence.

Technicznie to już jest dystrybucja. Brakuje głównie tego, żeby tak się przedstawiała.

## Do zrobienia przed zgłoszeniem

- [ ] **Kanał wsparcia**: włączyć GitHub Discussions i dodać link na stronie.
- [ ] **Stabilne wydanie**: wydać 1.0 albo napisać wprost, że dana wersja jest stabilna.
      Numer 0.x wygląda dla nich jak wersja testowa.
- [ ] **`/etc/os-release`**: mały pakiet (np. `jantar-os-release`) z `NAME="Jantar"`,
      `ID=jantar` i `ID_LIKE=debian`, żeby zainstalowany system nie przedstawiał się
      jako czysty Debian. Recenzent sprawdzi to w pierwszej kolejności.
- [ ] **Skrót „Zainstaluj Jantar”** na pulpicie sesji live albo prosta aplikacja powitalna.
- [ ] **Podstrona o systemie** z opisem dystrybucji: baza Debian 13, instalator Calamares,
      aktualizacje przez apt, wymagania sprzętowe. Na stronie ma być jasne, że ISO
      instaluje pełny system, a nie służy tylko do wypróbowania pulpitu.
- [ ] Przygotować angielski opis do formularza zgłoszenia.
- [ ] Po wpisaniu na listę oczekujących poprosić użytkowników o „Recommend”.

Nazwy pliku ISO (`jantar-live-…-amd64.iso`) **nie trzeba zmieniać**. Słowo „live”
w nazwie jest normalne, tak samo nazywa obrazy Debian i Fedora.

## Ryzyko

DistroWatch śledzi dystrybucje, a nie środowiska graficzne. Jeśli ISO zostanie
odebrane jako „demo pulpitu” albo respin Debiana, zgłoszenie może zostać odrzucone.
Dlatego najważniejsze są punkty o tożsamości systemu (os-release, opis na stronie).

## Inne miejsca do promocji samego pulpitu

- Phoronix, OMG! Ubuntu, Linuxiac
- Reddit: r/linux, r/unixporn (zrzuty ekranu)
- Polskie serwisy: Linuxiarze.pl, OSWorld
