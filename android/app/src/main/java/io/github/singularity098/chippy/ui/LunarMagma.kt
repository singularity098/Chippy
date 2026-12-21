package io.github.singularity098.chippy.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R

/** What Chippy is, its version, who makes it and the licence. */
@Composable
fun AboutDialog(device: String, configPath: String, onDismiss: () -> Unit) {
    val look = LocalLook.current
    val context = LocalContext.current
    val uri = LocalUriHandler.current
    val version = remember { context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: "" }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Chippy", color = look.text) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("Version $version", color = look.textDim, style = MaterialTheme.typography.bodyMedium)
                Text("A music player for chiptunes, and everything else.", color = look.text, style = MaterialTheme.typography.bodyMedium)
                Text("Free software by", color = look.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp))
                LunarMagmaLogo(Modifier.width(210.dp))
                Text(
                    "Chippy's own code is under the MIT licence. The app as a whole is under the GPL 3, as some of the players built into it are.",
                    color = look.textDim,
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(top = 8.dp),
                )
                for (line in listOf(
                    stringResource(R.string.formats),
                    stringResource(R.string.sound_output, device),
                    stringResource(R.string.settings_file, configPath),
                )) Text(line, color = look.textDim, style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = onDismiss) { Text("Close", color = look.accent) } },
        dismissButton = {
            TextButton(onClick = { runCatching { uri.openUri("https://github.com/singularity098/Chippy") } }) {
                Text("Chippy on GitHub", color = look.textDim)
            }
        },
    )
}

/** The artwork's box in its own units. */
private const val LEFT = 16f
private const val TOP = 16f
private const val WIDTH = 332.6f
private const val HEIGHT = 139.7f

/** Where the word Magma starts and ends, for its gradient. */
private const val WORD_START = 158.3f
private const val WORD_END = 348.6f

/** Lunar Magma's logo, who makes Chippy, painted in the theme's colours. Give it a width; the height follows. */
@Composable
fun LunarMagmaLogo(modifier: Modifier = Modifier) {
    val look = LocalLook.current
    val stops = arrayOf(0f to look.paintA, 0.55f to look.paintB, 1f to look.paintC)
    val (moon, lunar, magma) = remember {
        listOf(MOON, LUNAR, MAGMA).map { PathParser().parsePathString(it).toPath() }
    }
    Canvas(modifier.aspectRatio(WIDTH / HEIGHT).semantics { contentDescription = "Lunar Magma" }) {
        scale(size.width / WIDTH, size.width / WIDTH, pivot = Offset.Zero) {
            translate(-LEFT, -TOP) {
                drawPath(moon, Brush.verticalGradient(*stops, startY = TOP, endY = TOP + HEIGHT))
                drawPath(lunar, look.text)
                drawPath(magma, Brush.horizontalGradient(*stops, startX = WORD_START, endX = WORD_END))
            }
        }
    }
}

private const val MOON =
    "M16.00 71.11A2.17 2.17 0 0 1 20.35 71.11V101.30A2.17 2.17 0 0 1 16.00 101.30ZM23.25 53.65A2.17 2.17 " +
    "0 0 1 27.60 53.65V118.77A2.17 2.17 0 0 1 23.25 118.77ZM30.50 49.50A2.17 2.17 0 0 1 34.85 49.50V122.9" +
    "1A2.17 2.17 0 0 1 30.50 122.91ZM37.75 35.86A2.17 2.17 0 0 1 42.10 35.86V136.54A2.17 2.17 0 0 1 37.75" +
    " 136.54ZM45.00 37.25A2.17 2.17 0 0 1 49.35 37.25V135.15A2.17 2.17 0 0 1 45.00 135.15ZM52.25 27.20A2." +
    "17 2.17 0 0 1 56.60 27.20V145.20A2.17 2.17 0 0 1 52.25 145.20ZM59.50 33.09A2.17 2.17 0 0 1 63.85 33." +
    "09V139.32A2.17 2.17 0 0 1 59.50 139.32ZM66.75 21.09A2.17 2.17 0 0 1 71.10 21.09V55.42A2.17 2.17 0 0 " +
    "1 66.75 55.42ZM66.75 106.91A2.17 2.17 0 0 1 71.10 106.91V151.25A2.17 2.17 0 0 1 66.75 151.25ZM74.00 " +
    "23.07A2.17 2.17 0 0 1 78.35 23.07V40.33A2.17 2.17 0 0 1 74.00 40.33ZM74.00 123.22A2.17 2.17 0 0 1 78" +
    ".35 123.22V148.07A2.17 2.17 0 0 1 74.00 148.07ZM81.25 18.18A2.17 2.17 0 0 1 85.60 18.18V37.14A2.17 2" +
    ".17 0 0 1 81.25 37.14ZM81.25 126.44A2.17 2.17 0 0 1 85.60 126.44V152.91A2.17 2.17 0 0 1 81.25 152.91" +
    "ZM88.50 21.41A2.17 2.17 0 0 1 92.85 21.41V28.81A2.17 2.17 0 0 1 88.50 28.81ZM88.50 134.95A2.17 2.17 " +
    "0 0 1 92.85 134.95V149.50A2.17 2.17 0 0 1 88.50 149.50ZM95.75 19.37A2.17 2.17 0 0 1 100.10 19.37V28." +
    "05A2.17 2.17 0 0 1 95.75 28.05ZM95.75 133.77A2.17 2.17 0 0 1 100.10 133.77V153.48A2.17 2.17 0 0 1 95" +
    ".75 153.48ZM103.00 20.41A2.17 2.17 0 0 1 107.35 20.41V26.21A2.17 2.17 0 0 1 103.00 26.21ZM103.00 139" +
    ".48A2.17 2.17 0 0 1 107.35 139.48V148.56A2.17 2.17 0 0 1 103.00 148.56ZM110.25 22.29A2.17 2.17 0 0 1" +
    " 114.60 22.29V25.47A2.17 2.17 0 0 1 110.25 25.47ZM110.25 138.16A2.17 2.17 0 0 1 114.60 138.16V148.75" +
    "A2.17 2.17 0 0 1 110.25 148.75ZM117.50 139.03A2.17 2.17 0 0 1 121.85 139.03V144.82A2.17 2.17 0 0 1 1" +
    "17.50 144.82ZM124.75 136.45A2.17 2.17 0 0 1 129.10 136.45V142.25A2.17 2.17 0 0 1 124.75 142.25ZM132." +
    "00 133.96A2.17 2.17 0 0 1 136.35 133.96V137.14A2.17 2.17 0 0 1 132.00 137.14Z"

private const val LUNAR =
    "M161.54 78.87V53.37H164.72V76.21H184.91V78.87ZM203.93 79.23Q200.18 79.23 198.02 78.41Q195.86 77.59 1" +
    "94.95 75.66Q194.03 73.72 194.03 70.37V59.74H197.24V70.37Q197.24 72.26 197.54 73.48Q197.85 74.7 198.6" +
    "3 75.38Q199.41 76.05 200.83 76.31Q202.25 76.58 204.49 76.58Q207.81 76.58 209.71 76.03Q211.6 75.48 21" +
    "2.39 74.31Q213.18 73.14 213.18 71.27V59.74H216.36V78.87H213.18V76.33Q212.48 77.29 211.42 77.94Q210.3" +
    "5 78.59 208.58 78.91Q206.8 79.23 203.93 79.23ZM226.75 78.87V59.74H229.93V62.28Q230.65 61.32 231.7 60" +
    ".67Q232.76 60.03 234.52 59.7Q236.29 59.38 239.16 59.38Q242.92 59.38 245.08 60.11Q247.25 60.84 248.16" +
    " 62.72Q249.07 64.59 249.07 68.03V78.87H245.87V68.03Q245.87 66.07 245.54 64.87Q245.21 63.68 244.4 63." +
    "06Q243.6 62.45 242.18 62.24Q240.77 62.04 238.6 62.04Q235.28 62.04 233.39 62.58Q231.49 63.13 230.71 6" +
    "4.3Q229.93 65.47 229.93 67.35V78.87ZM269.35 79.23Q265.92 79.23 263.68 78.88Q261.45 78.52 260.36 77.3" +
    "1Q259.27 76.1 259.27 73.54Q259.27 70.93 260.3 69.71Q261.32 68.49 263.53 68.13Q265.75 67.76 269.35 67" +
    ".76Q272.27 67.76 274.25 67.9Q276.23 68.03 277.79 68.36Q277.75 66.15 277.49 64.88Q277.22 63.61 276.49" +
    " 63Q275.76 62.38 274.36 62.21Q272.95 62.04 270.63 62.04Q267.97 62.04 266.47 62.15Q264.97 62.27 264.2" +
    "9 62.57Q263.61 62.87 263.43 63.43Q263.26 63.99 263.26 64.89H260.07Q260.07 63.1 260.56 62Q261.05 60.9" +
    "1 262.23 60.34Q263.41 59.78 265.46 59.58Q267.51 59.38 270.63 59.38Q273.98 59.38 276.03 59.81Q278.08 " +
    "60.24 279.16 61.36Q280.23 62.48 280.6 64.49Q280.97 66.5 280.97 69.67V78.87H277.79V77.56Q277.22 78.16" +
    " 276.23 78.52Q275.23 78.89 273.58 79.06Q271.93 79.23 269.35 79.23ZM269.35 76.65Q272.19 76.65 273.88 " +
    "76.58Q275.58 76.51 276.42 76.21Q277.25 75.91 277.52 75.25Q277.79 74.59 277.79 73.39V70.45L269.35 70." +
    "35Q267.11 70.32 265.74 70.41Q264.37 70.5 263.66 70.81Q262.94 71.12 262.7 71.77Q262.46 72.43 262.46 7" +
    "3.54Q262.46 74.62 262.7 75.25Q262.94 75.88 263.66 76.18Q264.37 76.48 265.74 76.56Q267.11 76.65 269.3" +
    "5 76.65ZM291.49 78.87V59.74H294.68V62.38Q295.21 61.54 295.75 60.97Q296.29 60.41 297.16 60.08Q298.03 " +
    "59.74 299.52 59.6Q301.02 59.46 303.46 59.46V62.14Q300.17 62.14 298.37 62.37Q296.57 62.6 295.79 63.16" +
    "Q295.01 63.71 294.84 64.69Q294.68 65.67 294.68 67.18V78.87Z"

private const val MAGMA =
    "M161.6 123.07V97.57H166.35L181.77 118.37L196.97 97.57H201.71V123.07H198.53V100.46L183.3 121.39H180.4" +
    "1L164.79 100.46V123.07ZM223.19 123.43Q219.75 123.43 217.52 123.08Q215.28 122.72 214.2 121.51Q213.11 " +
    "120.3 213.11 117.74Q213.11 115.13 214.13 113.91Q215.15 112.69 217.37 112.33Q219.58 111.96 223.19 111" +
    ".96Q226.11 111.96 228.08 112.1Q230.06 112.23 231.62 112.56Q231.59 110.35 231.32 109.08Q231.06 107.81" +
    " 230.32 107.2Q229.59 106.58 228.19 106.41Q226.79 106.24 224.46 106.24Q221.81 106.24 220.31 106.35Q21" +
    "8.8 106.47 218.12 106.77Q217.44 107.07 217.27 107.63Q217.09 108.19 217.09 109.09H213.91Q213.91 107.3" +
    " 214.4 106.2Q214.89 105.11 216.06 104.54Q217.24 103.98 219.29 103.78Q221.34 103.58 224.46 103.58Q227" +
    ".82 103.58 229.87 104.01Q231.92 104.44 232.99 105.56Q234.06 106.68 234.43 108.69Q234.81 110.7 234.81" +
    " 113.87V123.07H231.62V121.76Q231.06 122.36 230.06 122.72Q229.06 123.09 227.41 123.26Q225.76 123.43 2" +
    "23.19 123.43ZM223.19 120.85Q226.02 120.85 227.72 120.78Q229.41 120.71 230.25 120.41Q231.09 120.11 23" +
    "1.35 119.45Q231.62 118.79 231.62 117.59V114.65L223.19 114.55Q220.94 114.52 219.58 114.61Q218.21 114." +
    "7 217.49 115.01Q216.78 115.32 216.54 115.97Q216.3 116.63 216.3 117.74Q216.3 118.82 216.54 119.45Q216" +
    ".78 120.08 217.49 120.38Q218.21 120.68 219.58 120.76Q220.94 120.85 223.19 120.85ZM256.73 130.36Q254." +
    "19 130.36 252.1 130.23Q250.02 130.11 248.53 129.64Q247.03 129.16 246.22 128.14Q245.41 127.12 245.41 " +
    "125.34H248.59Q248.59 126.51 249.5 127Q250.4 127.5 252.21 127.6Q254.02 127.7 256.73 127.7Q258.74 127." +
    "7 260.16 127.58Q261.59 127.45 262.5 126.85Q263.4 126.26 263.83 124.85Q264.25 123.45 264.25 120.91V12" +
    "0.46Q263.09 121.96 261.05 122.44Q259.02 122.92 256.01 122.92Q252.91 122.92 250.72 122.56Q248.53 122." +
    "21 247.16 121.21Q245.79 120.21 245.16 118.32Q244.53 116.43 244.53 113.37Q244.53 110.12 245.16 108.16" +
    "Q245.79 106.2 247.16 105.21Q248.53 104.23 250.72 103.9Q252.91 103.58 256.01 103.58Q259.02 103.58 261" +
    ".05 104.02Q263.09 104.46 264.25 105.97V103.94H267.44V121.04Q267.37 124.2 266.64 126.07Q265.91 127.93" +
    " 264.56 128.86Q263.2 129.78 261.24 130.07Q259.27 130.36 256.73 130.36ZM264.25 113.37Q264.25 111 263." +
    "96 109.58Q263.67 108.16 262.83 107.44Q261.99 106.72 260.36 106.48Q258.72 106.24 256.01 106.24Q253.16" +
    " 106.24 251.49 106.48Q249.82 106.72 249.01 107.44Q248.19 108.16 247.95 109.58Q247.71 111 247.71 113." +
    "37Q247.71 115.53 247.95 116.89Q248.19 118.26 249 118.99Q249.81 119.72 251.48 119.99Q253.16 120.26 25" +
    "6.01 120.26Q258.72 120.26 260.36 119.99Q261.99 119.72 262.83 118.99Q263.67 118.26 263.96 116.89Q264." +
    "25 115.53 264.25 113.37ZM277.82 123.07V103.94H281.01V106.32Q281.72 105.36 282.72 104.71Q283.71 104.0" +
    "6 285.26 103.74Q286.82 103.41 289.24 103.41Q292.25 103.41 294.14 104.23Q296.03 105.04 296.93 107.03Q" +
    "297.74 105.77 298.89 104.97Q300.03 104.16 301.77 103.79Q303.5 103.41 306.04 103.41Q309.06 103.41 310" +
    ".96 104.24Q312.85 105.06 313.74 107.03Q314.62 109.01 314.62 112.44V123.07H311.44V112.44Q311.44 109.8" +
    "2 310.89 108.45Q310.34 107.08 309.07 106.58Q307.8 106.07 305.64 106.07Q301.41 106.07 299.61 107.31Q2" +
    "97.81 108.56 297.81 111.38V111.37Q297.82 111.88 297.82 112.44V123.07H294.64V112.44Q294.64 109.82 294" +
    ".09 108.45Q293.54 107.08 292.27 106.58Q291 106.07 288.84 106.07Q284.61 106.07 282.81 107.31Q281.01 1" +
    "08.56 281.01 111.38V123.07ZM334.92 123.43Q331.48 123.43 329.25 123.08Q327.02 122.72 325.93 121.51Q32" +
    "4.84 120.3 324.84 117.74Q324.84 115.13 325.86 113.91Q326.88 112.69 329.1 112.33Q331.32 111.96 334.92" +
    " 111.96Q337.84 111.96 339.82 112.1Q341.79 112.23 343.35 112.56Q343.32 110.35 343.05 109.08Q342.79 10" +
    "7.81 342.06 107.2Q341.33 106.58 339.92 106.41Q338.52 106.24 336.2 106.24Q333.54 106.24 332.04 106.35" +
    "Q330.54 106.47 329.85 106.77Q329.17 107.07 329 107.63Q328.83 108.19 328.83 109.09H325.64Q325.64 107." +
    "3 326.13 106.2Q326.62 105.11 327.8 104.54Q328.98 103.98 331.03 103.78Q333.08 103.58 336.2 103.58Q339" +
    ".55 103.58 341.6 104.01Q343.65 104.44 344.72 105.56Q345.79 106.68 346.17 108.69Q346.54 110.7 346.54 " +
    "113.87V123.07H343.35V121.76Q342.79 122.36 341.79 122.72Q340.8 123.09 339.14 123.26Q337.49 123.43 334" +
    ".92 123.43ZM334.92 120.85Q337.76 120.85 339.45 120.78Q341.14 120.71 341.98 120.41Q342.82 120.11 343." +
    "09 119.45Q343.35 118.79 343.35 117.59V114.65L334.92 114.55Q332.68 114.52 331.31 114.61Q329.94 114.7 " +
    "329.22 115.01Q328.51 115.32 328.27 115.97Q328.03 116.63 328.03 117.74Q328.03 118.82 328.27 119.45Q32" +
    "8.51 120.08 329.22 120.38Q329.94 120.68 331.31 120.76Q332.68 120.85 334.92 120.85Z"
