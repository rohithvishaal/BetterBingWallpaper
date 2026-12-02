# Better Bing Wallpaper

A Windows app that downloads Bing's picture of the day, sets it as your desktop wallpaper, and keeps the pictures in a folder you can browse. Each picture shows where it was taken and who photographed it, using the details Bing publishes with it.

It runs in the system tray. Closing the window hides it there, and the app checks Bing for a new picture while it waits.

It was written for one desktop and tested on Windows 11 only.

![The main window: a grid of past pictures, the current wallpaper card, and the selected picture with its location and photographer](docs/screenshots/main.png)

The orange card and the orange border in the grid mark the current wallpaper. The blue border marks the selected picture.

![Searching for "utah" narrows the grid to two pictures](docs/screenshots/search.png)

Searching for "utah". The year, month and day lists work the same way.

![First start on an empty folder, with a bar showing 11 of 15 pictures downloaded](docs/screenshots/downloading.png)

First start with no pictures yet. The bar under the title shows the download.

## Install

1. Download `better-bing-wallpaper.exe` from the [latest release](../../releases/latest).
2. Run it. The first start downloads Bing's last 15 days of pictures, which takes a few seconds on a fast connection.

The exe is not code-signed, so Windows SmartScreen may warn about it. Choose "More info", then "Run anyway". The release page lists the SHA-256 of the file so you can compare it with the one you downloaded.

To have it start when you sign in, switch on "Start with Windows" at the bottom right of the window. It then starts hidden in the tray.

## What it does

- Downloads the 4K (3840x2160) JPEG of each day's picture, or the 1920x1080 one if 4K is not available.
- Sets the newest picture as the wallpaper (Fill style) when it downloads it. Pictures you pick yourself are not replaced until the next new day arrives.
- Fills in missed days. Bing only serves the last 15 days, so a gap longer than that cannot be recovered.
- Shows a download bar under the title while pictures are coming in. When it finishes, a note such as "Downloaded 15 new pictures" replaces the picture count for a few seconds.
- Shows the title, location and photographer of the selected picture.
- Marks the current wallpaper with an orange card at the top and an orange border in the grid.

The details are text only: the picture files contain no EXIF or GPS data, and Bing does not publish coordinates, so the app cannot show a map position.

Pictures are saved as `bing_YYYY-MM-DD.jpg` in `%USERPROFILE%\Pictures\wallpapers`, each with a `.json` file next to it that holds Bing's details. The date in the name is the one Bing gives the picture. Older pictures in that folder that have no `.json` file are matched to Bing's feed by file size when possible. Otherwise they show only their date.

The app creates the folder if it does not exist. It never deletes pictures from it. The folder is fixed: the app always uses `%USERPROFILE%\Pictures\wallpapers`, even if Windows redirects your Pictures folder elsewhere (for example to OneDrive), and there is no setting to change it.

## Using it

- Click a picture, then "Set as wallpaper".
- Type in the search box to match words in the title, place, photographer or date. All words must match.
- The year, month and day lists work on their own. Choosing day 2 alone shows the 2nd of every month in every year. A month and a day together match across all years. Each list only offers values that still have pictures under the other selections. "Clear" resets everything.
- Page Up, Page Down, Home and End move through the grid. Turning the mouse wheel quickly speeds it up.
- Starting the exe a second time while it is in the tray opens the window.

Clicking the orange card selects the current wallpaper and clears any filters that hide it.

## Checking for new pictures

The app checks Bing when it starts, when you open the window from the tray, when you press Refresh, and about every 2 hours while it runs. If a check fails, for example because the network is not up yet after waking, it tries again within 10 minutes. Nothing else is contacted. The only address it connects to is `www.bing.com`.

## Without internet

The pictures you already have keep working. When Bing cannot be reached, the line under the title reads "Can't reach Bing. Will retry shortly.", and on a first start with no pictures the grid says to check your connection. The app tries again within 10 minutes. A download that breaks halfway is deleted and fetched again on the next attempt. Opening a picture, searching and setting a wallpaper do not need a connection.

## Memory and speed

Measured on one PC, Windows 11, 2560x1440 at 150% scaling:

- CPU rendering (the default): about 30 to 40 MB of private memory with the window open.
- GPU rendering (the "GPU" switch, which restarts the app): about 250 to 300 MB. Redraws during a scroll took about 7 ms, against 25 to 45 ms with CPU rendering.
- With 3,650 pictures in the folder (ten years), memory stayed flat while scrolling from one end to the other and back. Only the thumbnails near the visible rows are kept.
- A thumbnail that has not been made before takes about 70 ms, and two are made at a time. After you jump far down the list, the visible screen fills in within about a second.
- Typing in the search box takes about 2 ms per keystroke at 3,650 pictures.

Thumbnails and larger previews are cached in `%LOCALAPPDATA%\bing-wall\cache`. At startup the app keeps the 200 most recent previews and deletes older ones. The GPU setting is stored in `%LOCALAPPDATA%\bing-wall\settings.txt`.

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

The app is built with [iced](https://github.com/iced-rs/iced) 0.14, with `tray-icon` for the tray and `ureq` for downloads. To test against a different folder, set the `BING_WALL_DIR` environment variable before starting it. In that mode the app does not set the wallpaper by itself.

## Not tested

- Windows 10, and any display setup other than the one above.
- The tray menu entries "Set latest as wallpaper" and "Quit", and clicking the tray icon with the left button.
- Clicking the orange card at the top while a filter hides the current wallpaper.
- A download that breaks halfway. Having no internet at all was tested, by pointing the app at an unreachable proxy.
- The fallback to CPU rendering on a PC with no usable GPU.
- Bing regions other than en-US. The app asks for the en-US feed.
- Moving the exe after turning on "Start with Windows". The startup entry stores the exe's path, so turn the switch off and on again after moving it.

## Pictures

The pictures belong to their photographers and to Microsoft. This repository holds the app's source and three screenshots that show a few reduced-size pictures from Bing's home page. The app itself only saves what Bing publishes there, to your own computer.
