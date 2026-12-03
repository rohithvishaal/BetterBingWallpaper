# Better Bing Wallpaper

Developers: the [codebase guide](docs/CODEBASE_GUIDE.md) explains how the four source files fit together, with diagrams and line numbers for v1.2.0.

A Windows app that downloads Bing's picture of the day, sets it as your desktop wallpaper, and keeps the pictures in a folder you can browse. Each picture shows where it was taken and who photographed it, using the details Bing publishes with it.

It runs in the system tray. Closing the window hides it there, and the app checks Bing for a new picture while it waits.

It was written for one desktop and tested on Windows 11 only.

![The main window: a grid of past pictures, the current wallpaper card, and the selected picture with its location and photographer](docs/screenshots/main.png)

The orange card and the orange border in the grid mark the current wallpaper. The blue border marks the selected picture.

![Searching for "utah" narrows the grid to two pictures](docs/screenshots/search.png)

Searching for "utah". The year, month and day lists work the same way.

![The Favourites tab with four favourited pictures, the Export ZIP button, and the export message at the bottom of the sidebar](docs/screenshots/favourites.png)

The Favourites tab shows your saved pictures and lets you export them to a ZIP file.

![First start on an empty folder, with a bar showing 11 of 15 pictures downloaded](docs/screenshots/downloading.png)

First start with no pictures yet. The bar under the title shows the download.

## Install

1. Download `better-bing-wallpaper.exe` from the [latest release](../../releases/latest).
2. Run it. The first start downloads Bing's last 15 days of pictures, which takes a few seconds on a fast connection.

The exe is not code-signed, so Windows SmartScreen may warn about it. Choose "More info", then "Run anyway". The release page lists the SHA-256 of the file so you can compare it with the one you downloaded.

To have it start when you sign in, open Settings and switch on "Start with Windows". It then starts hidden in the tray.

## What it does

- Downloads the 4K (3840x2160) JPEG of each day's picture, or the 1920x1080 one if 4K is not available.
- Sets the newest picture as the wallpaper (Fill style) when it downloads it. Pictures you pick yourself are not replaced until the next new day arrives. If the app was closed before it could set a new picture, it sets it at the next start.
- Fills in missed days. Bing only serves the last 15 days, so a gap longer than that cannot be recovered.
- Shows a download bar under the title while pictures are coming in. When it finishes, a note such as "Downloaded 15 new pictures" replaces the picture count for a few seconds.
- Shows the title, location and photographer of the selected picture.
- Marks the current wallpaper with an orange card at the top and an orange border in the grid.
- Lets you mark pictures as favourites, browse them in a Favourites tab, and export them into a ZIP file.

The details are text only: the picture files contain no EXIF or GPS data, and Bing does not publish coordinates, so the app cannot show a map position.

Pictures are saved as `bing_YYYY-MM-DD.jpg` in a `wallpapers` folder inside your Pictures folder (you can choose another one in Settings), each with a `.json` file next to it that holds Bing's details. The date in the name is the one Bing gives the picture. Older pictures in that folder that have no `.json` file are matched to Bing's feed by file size when possible. Otherwise they show only their date.

The app creates the folder if it does not exist and never deletes pictures from it. The default follows Windows if your Pictures folder is redirected, for example to OneDrive. If `%USERPROFILE%\Pictures\wallpapers` already exists, it keeps using that one.

## Using it

- Click a picture, then "Set as wallpaper".
- Type in the search box to match words in the title, place, photographer or date. All words must match.
- The year, month and day lists work on their own. Choosing day 2 alone shows the 2nd of every month in every year. A month and a day together match across all years. Each list only offers values that still have pictures under the other selections. "Clear" resets everything.
- Page Up, Page Down, Home and End move through the grid. Turning the mouse wheel quickly speeds it up.
- Click the heart icon on any thumbnail or on the large preview to add or remove a favourite. Open the Favourites tab to view only your favourited pictures; search and the year, month and day lists work there too.
- In the Favourites tab, click "Export ZIP" and choose where to save the archive. The ZIP stores the favourited `.jpg` files without re-compressing them, and the result appears at the bottom of the left sidebar.
- Starting the exe a second time while it is in the tray opens the window.

Clicking the orange card selects the current wallpaper, switches back to the All tab if needed, and clears any filters that hide it.

## Settings

The Settings button next to Refresh opens these in the right-hand pane:

- Picture folder. "Change..." opens a folder picker. If the current folder has pictures, the app asks whether to move them: Yes moves them (with a progress bar), No leaves them where they are and saves new pictures in the new folder, Cancel keeps the current folder. A picture that already exists in the new folder is never overwritten. If the wallpaper was one of the moved pictures, Windows is pointed at its new location.
- Thumbnail cache. "Change..." picks another folder for the thumbnails and previews; the old copies are deleted because they can be made again. "Clear cache" deletes them now and shows how much space that freed. In either case only files the app made (named `bing_..._t2.png` or `bing_..._p.jpg`) are deleted, so a folder that holds other files is safe to use.
- Start with Windows, Auto-update and GPU rendering switches.

## Checking for new pictures

The app checks Bing when it starts, when you open the window from the tray, when you press Refresh, and about every 2 hours while it runs. If a check fails, for example because the network is not up yet after waking, it tries again within 10 minutes. Pictures come from `www.bing.com`. The update check below is the only other network use.

## Updates

From version 1.1.0 the app updates itself from this repository's releases. Version 1.0.0 has no updater, so download 1.1.0 once by hand.

- At startup and then once a day it asks GitHub (`api.github.com`) for the latest release. If that is newer, it downloads the attached exe from GitHub next to the running one, as `better-bing-wallpaper.exe.new`.
- The download is used only if its SHA-256 matches the digest GitHub publishes for the file. Otherwise it is deleted and the app keeps running as it was.
- If the window is closed (the app is in the tray), the new version is installed as soon as the app is not downloading pictures, moving them or changing the wallpaper, and it starts hidden in the tray. If the window is open, an "Update" button appears where Refresh normally is; it is greyed out while the app is busy, and closing the window installs the update too.
- Installing renames the running exe to `better-bing-wallpaper.exe.old`, puts the new one in its place and starts it. The new copy deletes the `.old` file.
- Switch off "Auto-update" in Settings to stop the checks. This also deletes a downloaded update that has not been installed yet. Settings also shows the running version.

The exe needs to sit in a folder you can write to, such as your Downloads folder or `%LOCALAPPDATA%\Programs`. In a protected folder like `C:\Program Files` the update fails with a message and the app carries on. A copy built from source and run from its Cargo `target` folder never replaces itself.

The update from 1.1.0 to 1.2.0 was installed this way from the real GitHub release. Before that, updating was tested against a local stand-in for GitHub's release API: with the window hidden, with it open, on closing it, and with a wrong SHA-256, which was refused.

## Without internet

The pictures you already have keep working. When Bing cannot be reached, the line under the title reads "Can't reach Bing. Will retry shortly.", and on a first start with no pictures the grid says to check your connection. The app tries again within 10 minutes. A download that breaks halfway is deleted and fetched again on the next attempt. Opening a picture, searching and setting a wallpaper do not need a connection.

If the picture folder cannot be written to, for example because its drive is unplugged or you have no write access, the line under the title reads "Can't save to the picture folder." instead, and an empty grid names the folder. Nothing is downloaded until the folder works again, and the app checks it again every 10 minutes.

## Memory and speed

Measured on one PC, Windows 11, 2560x1440 at 150% scaling:

- CPU rendering (the default): about 30 to 40 MB of private memory with the window open.
- GPU rendering (the switch in Settings, which restarts the app): about 250 to 300 MB. Redraws during a scroll took about 7 ms, against 25 to 45 ms with CPU rendering.
- With 3,650 pictures in the folder (ten years), memory stayed flat while scrolling from one end to the other and back. Only the thumbnails near the visible rows are kept.
- A thumbnail that has not been made before takes about 70 ms, and two are made at a time. After you jump far down the list, the visible screen fills in within about a second.
- Typing in the search box takes about 2 ms per keystroke at 3,650 pictures.

Thumbnails and larger previews are cached in `%LOCALAPPDATA%\bing-wall\cache` unless you choose another folder. At startup the app keeps the 200 most recent previews and deletes older ones. Settings are stored in `%LOCALAPPDATA%\bing-wall\settings.txt`, and favourites (as `YYYY-MM-DD` dates) in `%LOCALAPPDATA%\bing-wall\favourites.txt`.

## Build from source

You need Rust with the GNU toolchain and a MinGW-w64 compiler. Visual Studio is not required.

```powershell
winget install Rustlang.Rustup
rustup toolchain install stable-x86_64-pc-windows-gnu --profile minimal
winget install BrechtSanders.WinLibs.POSIX.UCRT
```

Open a new terminal so the compiler is on your PATH, then:

```powershell
.\build.ps1
```

The exe is written to `target\release\better-bing-wallpaper.exe` and is about 10 MB. It only depends on DLLs that ship with Windows.

The app is built with [iced](https://github.com/iced-rs/iced) 0.14, with `tray-icon` for the tray and `ureq` for downloads.

New to the code? Start with the [codebase guide](docs/CODEBASE_GUIDE.md).

## Not tested

- Windows 10, and any display setup other than the one above.
- The tray menu entries "Set latest as wallpaper" and "Quit", and clicking the tray icon with the left button.
- Clicking the orange card at the top while a filter hides the current wallpaper.
- A download from Bing that breaks halfway. It was tested only against a local server that closed the connection early or sent nothing, and the broken file was deleted each time. Having no internet at all was tested, by pointing the app at an unreachable proxy.
- An update when the exe sits in a folder the user cannot write to.
- A picture folder or thumbnail cache on a network share, including one that disconnects. The app checks these folders in the background so a slow share does not freeze the window, but this was only tried with a share address that does not answer.
- A disk that fills up while pictures download. The app tests the folder by writing a tiny file, which can still succeed on a full disk, so this case may be reported as "Can't reach Bing".
- The fallback to CPU rendering on a PC with no usable GPU.
- Bing regions other than en-US. The app asks for the en-US feed.
- Moving the exe after turning on "Start with Windows". The startup entry stores the exe's path, so turn the switch off and on again after moving it.
- Exporting favourites when the collection has more than 4 GB of images or when a picture file is missing at export time (verified only by unit tests on small sample files, not with a full multi-gigabyte archive).

## Pictures

The pictures belong to their photographers and to Microsoft. This repository holds the app's source and four screenshots that show a few reduced-size pictures from Bing's home page. The app itself only saves what Bing publishes there, to your own computer.
