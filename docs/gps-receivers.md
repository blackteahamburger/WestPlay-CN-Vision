# GPS receivers and tablet mounts

**Prefer tablet** selects where WestPlay appears. This works with both stock screens and vehicle packages.

| Prefer tablet | Vehicle display and its registered mirrors | WestPlay Tablet | Bundled GPS phones and tablets |
| --- | --- | --- | --- |
| Off | WestPlay, or the original display after handover | Blank | Accessory navigation |
| On | Original vehicle display | WestPlay | WestPlay |

The table assumes both groups are fitted and supported. If only one group is available, it shows WestPlay with either setting. Looking away does not transfer control. A display can show its original navigation only when the underlying map is present.

The tablet group selects one controller in this order.

1. A standalone WestPlay Tablet.
2. A GPS tablet.
3. A landscape GPS phone.
4. A portrait GPS phone.
5. A legacy GPS without a measured screen.

The bundled layouts distinguish landscape tablets up to 16∶9 from wider phones. Within each class the closest match to the original tablet aspect ratio wins, followed by the lowest screen code. Draw order does not affect the result once the devices are known. Removing the controller hands control to the next available device.

All screens in the active group stretch the same frame, including video, buttons and pointer, to fill their own surfaces. A single phone keeps its fitted page. When a standalone tablet is present, it supplies the original 1280 × 898 page. A different aspect ratio on a second screen can distort the picture. The instrument cluster remains separate.

WestPlay renders its phone display on a separate surface. The Workshop accessory keeps its own GPS definition, render target size and original texture.

On a vehicle display with navigation, the vehicle button reveals the underlying map and W returns to WestPlay. The tablet group has no vehicle button. Switching groups opens WestPlay on the selected display. The cursor is visible only while interaction is active.

The application and game plugin must both use bridge version 36.

## Generate the screen assets

Measure the visible width and height of each screen on the model in the same units. Use positive integers, decimals or fractions. If the model stretches a texture atlas, measure the physical area covered by the navigation page. Its pixel dimensions alone can give the wrong ratio.

Run the Python 3 helper once per distinct ratio and role. Use the directory where the game's `material/` folder belongs. These commands create a landscape controller and a portrait mirror.

```sh
python tools/scripts/receiver_texture.py my_mod 16 9 --role controller
python tools/scripts/receiver_texture.py my_mod 9 16 --role mirror
```

The helper writes a MAT, TOBJ and transparent DDS under `material/ui/westplay/`. It prints an `<img>` tag and a JSON field for the corresponding role. The pair in that field is the **DDS width and height**. Copy it exactly, including padding.

Place the tag in a `ui::text` layer above the original navigation page in the same active group. Register the child, set its parent and match all four visible edges, including any offset. Keep the printed UV values so only the active frame is sampled. Leave the underlying page intact for navigation handover. A separate accessory or map skin should also work when this package is disabled. One option is an empty overlay include in the accessory package that the receiver package overrides.

## Register the displays

At the package root, create `westplay/receivers.json` in UTF-8. The following entry matches the two commands above. Replace `example.car` with the folder name under `def/vehicle/truck/`. Omit the `vehicle.` prefix. Each dot-separated part must contain 1–12 lowercase ASCII letters, digits or underscores, with at most 56 characters including dots for the whole ID.

```json
{
  "example.car": {
    "controllers": [[1303, 736]],
    "mirrors": [[1423, 736]],
    "navigation": true,
    "splash": "default"
  }
}
```

- `controllers` must contain at least one generated controller pair. List mutually exclusive options together, such as alternative displays in one slot. Install exactly one controller at a time. It can be a phone or a built-in screen.
- `mirrors` is optional and defaults to an empty list. Include the generated pair for every mirror size used by the vehicle.
- `navigation` is a required boolean. Set it to `true` when the controller has a working navigation page underneath. The vehicle icon reveals that page and W returns to WestPlay. Set it to `false` for a display with no navigation page.
- `splash` is required and independent of navigation. Choose one of the startup behaviours below.
- `startup_delay_ms` is optional and defaults to zero. Set it to the length of a native welcome animation in milliseconds. After the electrics switch on, WestPlay waits for this interval before starting its intro and enabling the cluster and cabin displays. The timer stops while the game is paused. An engine start on the same power cycle does not reset the timer.

Combine pairs for the same role in one array. Screens with the same role and encoded ratio can share one pair and material. For a controller and mirror with identical proportions, generate both roles separately. Their DDS sizes differ. The registry identifies a display by size within the active vehicle, so two simultaneously fitted screens using the controller material cannot be distinguished.

Only registered dynamic sizes can display WestPlay. The application registers its bundled accessories separately. The tablet preference works without editing a vehicle declaration. A phone or a rear display registered as a mirror cannot take over from a vehicle's controller.

Each vehicle entry stands on its own. The last valid entry for an ID in the active profile's load order replaces the entire earlier entry, including its mirrors and artwork. Use only the fields above. A missing required field, a size in the wrong role or invalid custom artwork invalidates that vehicle's entry.

## Startup behaviour

- `"default"` uses WestPlay's usual vehicle brand selection.
- `"skip"` goes straight to the WestPlay intro.
- `"custom"` uses `westplay/boot/<id>.png` in the same package. For the example above, the path is `westplay/boot/example.car.png`. Supply a valid PNG of at most 256 KiB and at most 2048 pixels on each side.

The splash runs when the electrics go from off to on. Attaching to an already powered vehicle skips the brand splash. Starting the engine with the electrics already on does not replay it.

## Aspect ratio limits

The helper normalizes the longer edge to 1280 units and rounds the shorter edge to the nearest whole unit, with halves rounded up and a minimum of one. This gives a range from 1∶1280 through 1280∶1. More extreme ratios use the nearest endpoint. Quantization is most visible near those endpoints. When the page would exceed the Direct3D 11 texture limit of 16384 pixels on either axis, WestPlay reduces both page dimensions to fit. The encoded DDS still carries a 1280 × 720 frame.

## Tablet placement

Tablet mounts are independent of receiver registration. To override automatic placement, put one vehicle ID, accessory locator and `on` or `off` per line in `westplay/tablet_mounts.txt`. A `#` starts a comment.

```text
example.car toyhang off
example.car set_dashbrd on
example.car dock_l on
```

Use existing locators and valid SCS tokens, up to 12 characters per identifier part or slot. A custom slot uses the standing tablet model. The last valid rule for each vehicle and slot wins. Unmentioned slots retain automatic placement. These rules affect only generated accessories. Excluded vehicles, other packages' definitions and the shared dashboard set hookup keep their own behaviour.

After changing the active mods, save the profile and close the game so WestPlay can rebuild its screens package. Use matching application and plugin versions.

## Built-in displays and compatibility

New vehicle mods can register receivers without editing WestPlay or allocating a fixed slot. All existing receiver declarations and tablet mount files continue to use the formats above.

For maintainers, [stock.json](../crates/shared/screens/stock.json) and [addons.json](../crates/shared/screens/addons.json) describe the displays shipped with WestPlay. The plugin, host, installer and cabin UI read the same catalog. Every bundled display keeps its original slot. The DDS height is 720 plus the slot, and the bridge sends the slot plus one. Zero denotes no screen. Order in the files is irrelevant. Leave retired slots unused. The old [list](../crates/shared/screen_layouts.txt) is a frozen compatibility test fixture.

The optional models object limits a shared script to the listed vehicles. Each entry can describe visible glass and a UI profile. A layout can also specify a default profile, page height and coach behavior. [Installer rules](../crates/setup/src/game_mod/rules.json) reference layout IDs for GPS crops, interior copies and resolution overrides. The bundled Workshop adapter remains isolated in the installer. These built-in settings do not override a mod's explicit adaptive receiver.

### Existing bundled overrides

Some 3.1.0 scripts in the bundled patches replace a base script at the same path. ETS2's generic GPS override uses a dedicated `gps-compat` material (slot 21) with the previous tablet geometry and no map layer. It belongs to the original tablet group. Slot 20 remains retired. The two ATS Ford scripts use their own catalog materials and crop the texture padding. Installer tests track these three bindings.
