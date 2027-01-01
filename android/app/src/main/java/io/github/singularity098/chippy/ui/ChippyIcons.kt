// Generated from crates/chippy/ui/icons.slint: Chippy's own icons (line
// drawings on a 24 x 24 grid), the same on the desktop and on Android.
// Each is a stroked path (round ends) and/or a filled one (even-odd);
// Icon() tints both with the content colour.
package io.github.singularity098.chippy.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathFillType
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

private fun icon(name: String, line: String = "", solid: String = "", weight: Float = 2f, solidAlpha: Float = 1f): ImageVector =
    ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).apply {
        if (solid.isNotEmpty()) {
            addPath(addPathNodes(solid), fill = SolidColor(Color.Black), fillAlpha = solidAlpha, pathFillType = PathFillType.EvenOdd)
        }
        if (line.isNotEmpty()) {
            addPath(
                addPathNodes(line),
                stroke = SolidColor(Color.Black),
                strokeLineWidth = weight,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            )
        }
    }.build()

object ChippyIcons {
    val Play: ImageVector by lazy {
        icon(
            "Play",
            solid = "M 8.2 4.6 A 1.2 1.2 0 0 1 10 3.6 L 19.4 10.9 A 1.4 1.4 0 0 1 19.4 13.1 L 10 20.4 A 1.2 1.2 0 0 1 8.2 19.4 Z",
        )
    }
    val Pause: ImageVector by lazy {
        icon(
            "Pause",
            solid = "M 6.5 5 L 10 5 L 10 19 L 6.5 19 Z M 14 5 L 17.5 5 L 17.5 19 L 14 19 Z",
        )
    }
    val Stop: ImageVector by lazy {
        icon(
            "Stop",
            solid = "M 7 6 L 17 6 A 1 1 0 0 1 18 7 L 18 17 A 1 1 0 0 1 17 18 L 7 18 A 1 1 0 0 1 6 17 L 6 7 A 1 1 0 0 1 7 6 Z",
        )
    }
    val Previous: ImageVector by lazy {
        icon(
            "Previous",
            solid = "M 5.5 5 L 8 5 L 8 19 L 5.5 19 Z M 18.5 5.6 L 18.5 18.4 A 0.9 0.9 0 0 1 17.1 19.1 L 9.4 12.7 A 0.9 0.9 0 0 1 9.4 11.3 L 17.1 4.9 A 0.9 0.9 0 0 1 18.5 5.6 Z",
        )
    }
    val Next: ImageVector by lazy {
        icon(
            "Next",
            solid = "M 16 5 L 18.5 5 L 18.5 19 L 16 19 Z M 5.5 5.6 L 5.5 18.4 A 0.9 0.9 0 0 0 6.9 19.1 L 14.6 12.7 A 0.9 0.9 0 0 0 14.6 11.3 L 6.9 4.9 A 0.9 0.9 0 0 0 5.5 5.6 Z",
        )
    }
    val Shuffle: ImageVector by lazy {
        icon(
            "Shuffle",
            line = "M 3 7 L 6.5 7 C 11.5 7 12.5 17 17.5 17 L 20.5 17 M 17.8 14.3 L 20.5 17 L 17.8 19.7 M 3 17 L 6.5 17 C 8.4 17 9.6 15.6 10.6 14 M 13.4 10 C 14.4 8.4 15.6 7 17.5 7 L 20.5 7 M 17.8 4.3 L 20.5 7 L 17.8 9.7",
            weight = 1.8f,
        )
    }
    val Repeat: ImageVector by lazy {
        icon(
            "Repeat",
            line = "M 4 11.5 L 4 9.5 A 3.5 3.5 0 0 1 7.5 6 L 19.5 6 M 16.8 3.3 L 19.5 6 L 16.8 8.7 M 20 12.5 L 20 14.5 A 3.5 3.5 0 0 1 16.5 18 L 4.5 18 M 7.2 20.7 L 4.5 18 L 7.2 15.3",
            weight = 1.8f,
        )
    }
    val RepeatOne: ImageVector by lazy {
        icon(
            "RepeatOne",
            line = "M 4 11.5 L 4 9.5 A 3.5 3.5 0 0 1 7.5 6 L 19.5 6 M 16.8 3.3 L 19.5 6 L 16.8 8.7 M 20 12.5 L 20 14.5 A 3.5 3.5 0 0 1 16.5 18 L 4.5 18 M 7.2 20.7 L 4.5 18 L 7.2 15.3 M 10.8 10.6 L 12.4 9.6 L 12.4 14.6",
            weight = 1.8f,
        )
    }
    val Folder: ImageVector by lazy {
        icon(
            "Folder",
            line = "M 3 6.5 A 1.5 1.5 0 0 1 4.5 5 L 9.3 5 L 11.3 7.2 L 19.5 7.2 A 1.5 1.5 0 0 1 21 8.7 L 21 17.5 A 1.5 1.5 0 0 1 19.5 19 L 4.5 19 A 1.5 1.5 0 0 1 3 17.5 Z",
            weight = 1.7f,
        )
    }
    val Archive: ImageVector by lazy {
        icon(
            "Archive",
            line = "M 6 3.5 L 18 3.5 A 2 2 0 0 1 20 5.5 L 20 18.5 A 2 2 0 0 1 18 20.5 L 6 20.5 A 2 2 0 0 1 4 18.5 L 4 5.5 A 2 2 0 0 1 6 3.5 Z M 12 3.5 L 12 5.3 M 10.6 6.6 L 13.4 6.6 M 12 7.9 L 12 9.4 M 10.6 10.7 L 13.4 10.7 M 10.6 13 L 13.4 13 L 13.4 16.4 L 10.6 16.4 Z",
            weight = 1.6f,
        )
    }
    val Note: ImageVector by lazy {
        icon(
            "Note",
            line = "M 9 18 L 9 5.6 L 19 3.6 L 19 16",
            solid = "M 9 18 A 2.6 2.2 0 1 1 3.8 18 A 2.6 2.2 0 1 1 9 18 Z M 19 16 A 2.6 2.2 0 1 1 13.8 16 A 2.6 2.2 0 1 1 19 16 Z",
            weight = 1.8f,
        )
    }
    val Chip: ImageVector by lazy {
        icon(
            "Chip",
            line = "M 7 5 L 17 5 A 2 2 0 0 1 19 7 L 19 17 A 2 2 0 0 1 17 19 L 7 19 A 2 2 0 0 1 5 17 L 5 7 A 2 2 0 0 1 7 5 Z M 9 2.5 L 9 5 M 12 2.5 L 12 5 M 15 2.5 L 15 5 M 9 19 L 9 21.5 M 12 19 L 12 21.5 M 15 19 L 15 21.5 M 2.5 9 L 5 9 M 2.5 12 L 5 12 M 2.5 15 L 5 15 M 19 9 L 21.5 9 M 19 12 L 21.5 12 M 19 15 L 21.5 15",
            solid = "M 9.2 9.2 L 14.8 9.2 L 14.8 14.8 L 9.2 14.8 Z",
            weight = 1.6f,
        )
    }
    val ChipIso: ImageVector by lazy {
        icon(
            "ChipIso",
            line = "M 3 8.6 L 12 3.4 L 21 8.6 L 12 13.8 Z M 3 8.6 L 3 11.6 L 12 16.8 L 21 11.6 L 21 8.6 M 12 13.8 L 12 16.8 M 5.97 13.32 L 5.97 15.92 M 9.03 15.08 L 9.03 17.68 M 14.97 15.08 L 14.97 17.68 M 18.03 13.32 L 18.03 15.92 M 10.38 11.2 L 12.36 10.06 L 9.48 8.39 L 11.64 7.14 L 14.52 8.81 L 16.5 7.66",
            weight = 1.4f,
        )
    }
    val File: ImageVector by lazy {
        icon(
            "File",
            line = "M 6.5 3 L 14 3 L 18.5 7.5 L 18.5 19.5 A 1.5 1.5 0 0 1 17 21 L 6.5 21 A 1.5 1.5 0 0 1 5 19.5 L 5 4.5 A 1.5 1.5 0 0 1 6.5 3 Z M 14 3 L 14 7.5 L 18.5 7.5",
            weight = 1.7f,
        )
    }
    val Export: ImageVector by lazy {
        icon(
            "Export",
            line = "M 12 3.5 L 12 14.5 M 7.5 10 L 12 14.5 L 16.5 10 M 4.5 15 L 4.5 19 A 1.5 1.5 0 0 0 6 20.5 L 18 20.5 A 1.5 1.5 0 0 0 19.5 19 L 19.5 15",
            weight = 1.8f,
        )
    }
    val Pads: ImageVector by lazy {
        icon(
            "Pads",
            line = "M 5 3.5 L 9 3.5 A 1.5 1.5 0 0 1 10.5 5 L 10.5 9 A 1.5 1.5 0 0 1 9 10.5 L 5 10.5 A 1.5 1.5 0 0 1 3.5 9 L 3.5 5 A 1.5 1.5 0 0 1 5 3.5 Z M 15 3.5 L 19 3.5 A 1.5 1.5 0 0 1 20.5 5 L 20.5 9 A 1.5 1.5 0 0 1 19 10.5 L 15 10.5 A 1.5 1.5 0 0 1 13.5 9 L 13.5 5 A 1.5 1.5 0 0 1 15 3.5 Z M 5 13.5 L 9 13.5 A 1.5 1.5 0 0 1 10.5 15 L 10.5 19 A 1.5 1.5 0 0 1 9 20.5 L 5 20.5 A 1.5 1.5 0 0 1 3.5 19 L 3.5 15 A 1.5 1.5 0 0 1 5 13.5 Z M 15 13.5 L 19 13.5 A 1.5 1.5 0 0 1 20.5 15 L 20.5 19 A 1.5 1.5 0 0 1 19 20.5 L 15 20.5 A 1.5 1.5 0 0 1 13.5 19 L 13.5 15 A 1.5 1.5 0 0 1 15 13.5 Z",
            weight = 1.8f,
        )
    }
    // A sheet of paper, a note in front of it: the lyrics.
    val Lyrics: ImageVector by lazy {
        icon(
            "Lyrics",
            line = "M 9.5 21 L 5 21 A 1.5 1.5 0 0 1 3.5 19.5 L 3.5 4 A 1.5 1.5 0 0 1 5 2.5 L 12.5 2.5 L 16.5 6.5 L 16.5 8 M 12.5 2.5 L 12.5 6.5 L 16.5 6.5 M 6.8 10 L 11.8 10 M 6.8 13.5 L 10.8 13.5 M 6.8 17 L 9 17 M 17.6 18.8 L 17.6 10.8 C 17.9 12.8 21.4 13 21.1 16",
            solid = "M 17.6 18.8 A 2.8 2.3 0 1 1 12 18.8 A 2.8 2.3 0 1 1 17.6 18.8 Z",
            weight = 1.7f,
        )
    }
    // The same sheet, a guitar in front of it: the guitar tab.
    val Tab: ImageVector by lazy {
        icon(
            "Tab",
            line = "M 7 21 L 5 21 A 1.5 1.5 0 0 1 3.5 19.5 L 3.5 4 A 1.5 1.5 0 0 1 5 2.5 L 12.5 2.5 L 16.5 6.5 L 16.5 8 M 12.5 2.5 L 12.5 6.5 L 16.5 6.5 M 6.8 10 L 12.5 10 M 6.8 13.5 L 9 13.5 M 16.86 14.64 L 21.3 10.2 M 20.63 9.17 L 22.33 10.87",
            solid = "M 10.05 21.45 C 6.46 17.87 10.17 14.89 12.36 15.37 C 13.21 15.49 13.09 14.16 14.06 13.43 C 15.4 12.33 16.43 13.37 17.28 14.22 C 18.13 15.07 19.17 16.1 18.07 17.44 C 17.34 18.41 16.01 18.29 16.13 19.14 C 16.61 21.33 13.63 25.04 10.05 21.45 Z M 14.78 17.87 A 1.15 1.15 0 1 1 12.48 17.87 A 1.15 1.15 0 1 1 14.78 17.87 Z",
            weight = 1.7f,
        )
    }
    // Three faders and a sparkle: adjustments and effects.
    val Adjust: ImageVector by lazy {
        icon(
            "Adjust",
            line = "M 5 4 L 5 12.8 M 5 17.2 L 5 20 M 12 4 L 12 6.8 M 12 11.2 L 12 20 M 19 13 L 19 14.3 M 19 18.7 L 19 20 M 7.2 15 A 2.2 2.2 0 1 1 2.8 15 A 2.2 2.2 0 1 1 7.2 15 Z M 14.2 9 A 2.2 2.2 0 1 1 9.8 9 A 2.2 2.2 0 1 1 14.2 9 Z M 21.2 16.5 A 2.2 2.2 0 1 1 16.8 16.5 A 2.2 2.2 0 1 1 21.2 16.5 Z",
            solid = "M 19 1.8 Q 19 6 23.2 6 Q 19 6 19 10.2 Q 19 6 14.8 6 Q 19 6 19 1.8 Z",
            weight = 1.8f,
        )
    }
    // One line parting into three, the middle one filled: muting instruments.
    val Stems: ImageVector by lazy {
        icon(
            "Stems",
            line = "M 3 12 L 8 12 C 12 12 11 5.5 16 5.5 M 8 12 L 16 12 M 8 12 C 12 12 11 18.5 16 18.5 M 20.7 5.5 A 2.2 2.2 0 1 1 16.3 5.5 A 2.2 2.2 0 1 1 20.7 5.5 Z M 20.7 12 A 2.2 2.2 0 1 1 16.3 12 A 2.2 2.2 0 1 1 20.7 12 Z M 20.7 18.5 A 2.2 2.2 0 1 1 16.3 18.5 A 2.2 2.2 0 1 1 20.7 18.5 Z",
            solid = "M 20.7 12 A 2.2 2.2 0 1 1 16.3 12 A 2.2 2.2 0 1 1 20.7 12 Z",
            weight = 1.8f,
        )
    }
    val Info: ImageVector by lazy {
        icon(
            "Info",
            line = "M 12 3 A 9 9 0 1 1 11.99 3 Z M 12 11 L 12 16.5 M 12 7.6 L 12 7.7",
            weight = 1.8f,
        )
    }
    val Image: ImageVector by lazy {
        icon(
            "Image",
            line = "M 5.5 4.5 L 18.5 4.5 A 1.5 1.5 0 0 1 20 6 L 20 18 A 1.5 1.5 0 0 1 18.5 19.5 L 5.5 19.5 A 1.5 1.5 0 0 1 4 18 L 4 6 A 1.5 1.5 0 0 1 5.5 4.5 Z M 4 16 L 9 11 L 13 15 L 15.5 12.5 L 20 17",
            solid = "M 17.5 8.5 A 1.6 1.6 0 1 1 17.49 8.5 Z",
            weight = 1.7f,
        )
    }
    val Up: ImageVector by lazy {
        icon(
            "Up",
            line = "M 12 19 L 12 5 M 6 11 L 12 5 L 18 11",
            weight = 2f,
        )
    }
    val Back: ImageVector by lazy {
        icon(
            "Back",
            line = "M 19 12 L 5 12 M 11 6 L 5 12 L 11 18",
            weight = 2f,
        )
    }
    val Forward: ImageVector by lazy {
        icon(
            "Forward",
            line = "M 5 12 L 19 12 M 13 6 L 19 12 L 13 18",
            weight = 2f,
        )
    }
    val Refresh: ImageVector by lazy {
        icon(
            "Refresh",
            line = "M 19.05 9.43 A 7.5 7.5 0 1 1 13.30 4.61 M 10.75 2.07 L 13.30 4.61 L 10.76 7.16",
            weight = 1.9f,
        )
    }
    val Network: ImageVector by lazy {
        icon(
            "Network",
            line = "M 5 3.5 L 19 3.5 A 1.5 1.5 0 0 1 20.5 5 L 20.5 11.5 A 1.5 1.5 0 0 1 19 13 L 5 13 A 1.5 1.5 0 0 1 3.5 11.5 L 3.5 5 A 1.5 1.5 0 0 1 5 3.5 Z M 7 8.25 L 7.1 8.25 M 10.5 8.25 L 17 8.25 M 12 13 L 12 17.5 M 2.5 19.5 L 10 19.5 M 14 19.5 L 21.5 19.5 M 14 19.5 A 2 2 0 1 1 9.99 19.5 A 2 2 0 1 1 14 19.5 Z",
            weight = 1.7f,
        )
    }
    val Link: ImageVector by lazy {
        icon(
            "Link",
            line = "M 10 13.5 A 4.2 4.2 0 0 0 16.3 14 L 19.3 11 A 4.2 4.2 0 0 0 13.3 5 L 11.8 6.5 M 14 10.5 A 4.2 4.2 0 0 0 7.7 10 L 4.7 13 A 4.2 4.2 0 0 0 10.7 19 L 12.2 17.5",
            weight = 1.8f,
        )
    }
    val Home: ImageVector by lazy {
        icon(
            "Home",
            line = "M 3.5 11 L 12 3.8 L 20.5 11 M 6 9 L 6 20 L 18 20 L 18 9 M 10 20 L 10 14.5 L 14 14.5 L 14 20",
            weight = 1.8f,
        )
    }
    val Eye: ImageVector by lazy {
        icon(
            "Eye",
            line = "M 2 12 C 5 7.68 8.5 6.5 12 6.5 C 15.5 6.5 19 7.68 22 12 C 19 16.32 15.5 17.5 12 17.5 C 8.5 17.5 5 16.32 2 12 Z",
            solid = "M 14.4 12 A 2.4 2.4 0 1 1 9.6 12 A 2.4 2.4 0 1 1 14.4 12 Z",
            weight = 1.4f,
        )
    }
    val Filter: ImageVector by lazy {
        icon(
            "Filter",
            line = "M 4 5 L 20 5 L 14 12.5 L 14 19 L 10 17 L 10 12.5 Z",
            weight = 1.8f,
        )
    }
    val Search: ImageVector by lazy {
        icon(
            "Search",
            line = "M 16 10.5 A 5.5 5.5 0 1 1 5 10.5 A 5.5 5.5 0 1 1 16 10.5 Z M 14.6 14.6 L 20 20",
            weight = 2f,
        )
    }
    val Gear: ImageVector by lazy {
        icon(
            "Gear",
            line = "M 18.98 9.53 L 21.39 10.00 L 21.39 14.00 L 18.98 14.47 L 18.68 15.19 L 20.05 17.22 L 17.22 20.05 L 15.19 18.68 L 14.47 18.98 L 14.00 21.39 L 10.00 21.39 L 9.53 18.98 L 8.81 18.68 L 6.78 20.05 L 3.95 17.22 L 5.32 15.19 L 5.02 14.47 L 2.61 14.00 L 2.61 10.00 L 5.02 9.53 L 5.32 8.81 L 3.95 6.78 L 6.78 3.95 L 8.81 5.32 L 9.53 5.02 L 10.00 2.61 L 14.00 2.61 L 14.47 5.02 L 15.19 5.32 L 17.22 3.95 L 20.05 6.78 L 18.68 8.81 Z M 15 12 A 3 3 0 1 1 9 12 A 3 3 0 1 1 15 12 Z",
            weight = 1.6f,
        )
    }
    val Menu: ImageVector by lazy {
        icon(
            "Menu",
            line = "M 4 6.5 L 20 6.5 M 4 12 L 20 12 M 4 17.5 L 20 17.5",
            weight = 2f,
        )
    }
    // The file browser's button: a side panel, shaded, sliding out.
    val SidePanel: ImageVector by lazy {
        icon(
            "SidePanel",
            line = "M 5 4 L 19 4 A 2 2 0 0 1 21 6 L 21 18 A 2 2 0 0 1 19 20 L 5 20 A 2 2 0 0 1 3 18 L 3 6 A 2 2 0 0 1 5 4 Z M 9.5 4 L 9.5 20 M 13.5 9 L 16.5 12 L 13.5 15",
            solid = "M 3 6 A 2 2 0 0 1 5 4 L 9.5 4 L 9.5 20 L 5 20 A 2 2 0 0 1 3 18 Z",
            weight = 1.8f,
            solidAlpha = 0.3f,
        )
    }
    // The same while the panel is open: the arrow turned round, to close it.
    val SidePanelClose: ImageVector by lazy {
        icon(
            "SidePanelClose",
            line = "M 5 4 L 19 4 A 2 2 0 0 1 21 6 L 21 18 A 2 2 0 0 1 19 20 L 5 20 A 2 2 0 0 1 3 18 L 3 6 A 2 2 0 0 1 5 4 Z M 9.5 4 L 9.5 20 M 16.5 9 L 13.5 12 L 16.5 15",
            solid = "M 3 6 A 2 2 0 0 1 5 4 L 9.5 4 L 9.5 20 L 5 20 A 2 2 0 0 1 3 18 Z",
            weight = 1.8f,
            solidAlpha = 0.3f,
        )
    }
    val Minus: ImageVector by lazy {
        icon(
            "Minus",
            line = "M 6 12 L 18 12",
            weight = 2f,
        )
    }
    val Plus: ImageVector by lazy {
        icon(
            "Plus",
            line = "M 6 12 L 18 12 M 12 6 L 12 18",
            weight = 2f,
        )
    }
    val ChevronLeft: ImageVector by lazy {
        icon(
            "ChevronLeft",
            line = "M 14.5 5.5 L 8 12 L 14.5 18.5",
            weight = 2f,
        )
    }
    val ChevronRight: ImageVector by lazy {
        icon(
            "ChevronRight",
            line = "M 9.5 5.5 L 16 12 L 9.5 18.5",
            weight = 2f,
        )
    }
    val ChevronDown: ImageVector by lazy {
        icon(
            "ChevronDown",
            line = "M 5.5 9.5 L 12 16 L 18.5 9.5",
            weight = 2f,
        )
    }
    val ChevronUp: ImageVector by lazy {
        icon(
            "ChevronUp",
            line = "M 5.5 14.5 L 12 8 L 18.5 14.5",
            weight = 2f,
        )
    }
    val Fretboard: ImageVector by lazy {
        icon(
            "Fretboard",
            line = "M 2.5 7.5 L 21.5 7.5 M 2.5 16.5 L 21.5 16.5 M 4 7.5 L 4 16.5 M 9 7.5 L 9 16.5 M 13.5 7.5 L 13.5 16.5 M 17.6 7.5 L 17.6 16.5 M 4 10.5 L 21.5 10.5 M 4 13.5 L 21.5 13.5",
            solid = "M 13.3 12 A 2.05 2.05 0 1 1 9.2 12 A 2.05 2.05 0 1 1 13.3 12 Z",
            weight = 1.6f,
        )
    }

    // Standard notation, on a staff whose lines are 3 apart (6 to 18): the
    // clefs (treble curling round G, bass round F), drawn 8 staff spaces
    // square; accidentals and flags centred for 4 and 3 spaces square.
    val ClefTreble: ImageVector by lazy {
        icon(
            "ClefTreble",
            line = "M 12.6 15.9 C 11.1 15.9 10.6 14.1 12 13.5 C 14 12.7 15.6 14.6 14.9 16.4 C 14.1 18.4 10.6 18.6 9.3 16.6 C 7.9 14.4 9.4 11.8 11.4 10.2 C 13.6 8.4 15 6.4 14.6 4.2 C 14.3 2.6 12.6 2.4 12 4.2 C 11.4 6 11.6 8 12.2 12 L 13.6 20.4 C 13.9 22.4 11.6 22.8 10.8 21.6",
            solid = "M 11.9 21.3 A 1 1 0 1 1 9.9 21.3 A 1 1 0 1 1 11.9 21.3 Z",
            weight = 1.3f,
        )
    }
    val ClefBass: ImageVector by lazy {
        icon(
            "ClefBass",
            line = "M 7.6 9.4 C 7.4 7 9.4 5.8 11.4 5.8 C 14.4 5.8 15.9 7.8 15.5 10.8 C 15.1 13.9 12.4 16.9 7.6 18.9",
            solid = "M 9.6 9.3 A 1.25 1.25 0 1 1 7.1 9.3 A 1.25 1.25 0 1 1 9.6 9.3 Z M 18.9 7.5 A 0.85 0.85 0 1 1 17.2 7.5 A 0.85 0.85 0 1 1 18.9 7.5 Z M 18.9 10.5 A 0.85 0.85 0 1 1 17.2 10.5 A 0.85 0.85 0 1 1 18.9 10.5 Z",
            weight = 1.3f,
        )
    }
    val Sharp: ImageVector by lazy {
        icon("Sharp", line = "M 10 4.5 L 10 21 M 14 3 L 14 19.5 M 7 10.5 L 17 8.5 M 7 15.5 L 17 13.5", weight = 1.5f)
    }
    val Flat: ImageVector by lazy {
        icon("Flat", line = "M 9 1 L 9 17 C 12 14.6 16.4 12.6 15.8 10.2 C 15.2 8 11.6 8.6 9 11.6", weight = 1.5f)
    }
    val Natural: ImageVector by lazy {
        icon("Natural", line = "M 9.5 3 L 9.5 16.5 L 14.5 15 M 14.5 21 L 14.5 7.5 L 9.5 9", weight = 1.5f)
    }
    val FlagUp: ImageVector by lazy {
        icon("FlagUp", line = "M 2 1 C 3 6 12 7 10 15", weight = 2.2f)
    }
    val FlagDown: ImageVector by lazy {
        icon("FlagDown", line = "M 2 23 C 3 18 12 17 10 9", weight = 2.2f)
    }
    val Pencil: ImageVector by lazy {
        icon(
            "Pencil",
            line = "M 4 20 L 5 15.5 L 16 4.5 L 19.5 8 L 8.5 19 Z M 13.5 7 L 17 10.5",
        )
    }
    val Close: ImageVector by lazy {
        icon(
            "Close",
            line = "M 6.5 6.5 L 17.5 17.5 M 17.5 6.5 L 6.5 17.5",
            weight = 2f,
        )
    }
    val Check: ImageVector by lazy {
        icon(
            "Check",
            line = "M 5 12.5 L 10 17.5 L 19 7",
            weight = 2.2f,
        )
    }
    val Trash: ImageVector by lazy {
        icon(
            "Trash",
            line = "M 4 6.5 L 20 6.5 M 9.5 6.5 L 9.5 4 L 14.5 4 L 14.5 6.5 M 6.2 6.5 L 7.2 20 L 16.8 20 L 17.8 6.5 M 10 10.5 L 10 16.5 M 14 10.5 L 14 16.5",
            weight = 1.7f,
        )
    }
    val Queue: ImageVector by lazy {
        icon(
            "Queue",
            line = "M 3.5 6 L 15 6 M 3.5 11 L 15 11 M 3.5 16 L 10 16 M 18 19 L 18 9.5 L 21 8.5",
            solid = "M 18 19 A 2.4 2 0 1 1 13.2 19 A 2.4 2 0 1 1 18 19 Z",
            weight = 1.7f,
        )
    }
    val More: ImageVector by lazy {
        icon(
            "More",
            solid = "M 13.6 5.5 A 1.6 1.6 0 1 1 10.4 5.5 A 1.6 1.6 0 1 1 13.6 5.5 Z M 13.6 12 A 1.6 1.6 0 1 1 10.4 12 A 1.6 1.6 0 1 1 13.6 12 Z M 13.6 18.5 A 1.6 1.6 0 1 1 10.4 18.5 A 1.6 1.6 0 1 1 13.6 18.5 Z",
        )
    }
    val Bars: ImageVector by lazy {
        icon(
            "Bars",
            solid = "M 4 10 L 7 10 L 7 20 L 4 20 Z M 10.5 4 L 13.5 4 L 13.5 20 L 10.5 20 Z M 17 13 L 20 13 L 20 20 L 17 20 Z",
        )
    }
    val Disc: ImageVector by lazy {
        icon(
            "Disc",
            line = "M 21 12 A 9 9 0 1 1 3 12 A 9 9 0 1 1 21 12 Z M 14.5 12 A 2.5 2.5 0 1 1 9.5 12 A 2.5 2.5 0 1 1 14.5 12 Z M 6.8 9.3 A 6 6 0 0 1 9.3 6.8",
            weight = 1.5f,
        )
    }
    val Volume: ImageVector by lazy {
        icon(
            "Volume",
            line = "M 15.5 8.8 A 4.5 4.5 0 0 1 15.5 15.2 M 18.4 5.8 A 8.6 8.6 0 0 1 18.4 18.2",
            solid = "M 3 9 L 7 9 L 12 4.5 L 12 19.5 L 7 15 L 3 15 Z",
            weight = 1.8f,
        )
    }
    val Mute: ImageVector by lazy {
        icon(
            "Mute",
            line = "M 15.5 9 L 21 15 M 21 9 L 15.5 15",
            solid = "M 3 9 L 7 9 L 12 4.5 L 12 19.5 L 7 15 L 3 15 Z",
            weight = 1.8f,
        )
    }
    val Open: ImageVector by lazy {
        icon(
            "Open",
            line = "M 17.25 9 L 17.25 7.5 L 12.75 3 L 5.25 3 A 1.5 1.5 0 0 0 3.75 4.5 L 3.75 19.5 A 1.5 1.5 0 0 0 5.25 21 L 15.75 21 A 1.5 1.5 0 0 0 17.25 19.5 M 12.75 3 L 12.75 7.5 L 17.25 7.5 M 9.75 10.5 L 13.25 10.5 L 14.75 12 L 20.25 12 L 20.25 18 L 9.75 18 Z",
            weight = 1.7f,
        )
    }
}

private val drawn = HashMap<Pair<String, String>, ImageVector>()

/**
 * An icon from path data the engine gives (what a part of the guitar tab
 * is played on): drawn as Chippy's own icons are, once for each.
 */
fun pathIcon(line: String, solid: String): ImageVector =
    drawn.getOrPut(line to solid) { icon("Instrument", line, solid, weight = 1.6f) }
