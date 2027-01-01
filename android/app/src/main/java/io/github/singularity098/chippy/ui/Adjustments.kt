package io.github.singularity098.chippy.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.EqBand
import io.github.singularity098.chippy.core.MidiState
import io.github.singularity098.chippy.core.NowState
import kotlin.math.roundToInt

private val Speeds = listOf(0.25f, 0.5f, 0.75f, 1f, 1.25f, 1.5f, 1.75f, 2f)

/** The track's notes can be found, and it isn't MIDI already. */
private val NowState?.canMidiMode get() = this != null && hasTrack && hasNotes && !midi

/**
 * Adjustments & Effects: everything that changes how the track is played
 * (speed, pitch, MIDI mode, the equalizer), in one sheet. The button is lit while any of it is on. (Muting
 * instruments has a button of its own, [MuteInstrumentsButton].)
 */
@Composable
fun AdjustmentsButton(store: Store, now: NowState?) {
    var open by rememberSaveable { mutableStateOf(false) }
    val midiOn = now.canMidiMode && now?.midiMode == true
    val eqOn = now?.eqOn == true && now.eqBands.any { it.gain != 0 }
    val on = midiOn || eqOn || (now?.speed ?: 1f) != 1f || (now?.pitch ?: 0) != 0
    IconButton(onClick = { open = true }) {
        Icon(
            ChippyIcons.Adjust,
            stringResource(R.string.adjustments),
            // Dimmed while the notes for MIDI mode are being found.
            Modifier.graphicsLayer(alpha = if (midiOn && now?.midiState == MidiState.PREPARING) 0.5f else 1f),
            tint = when {
                midiOn && now?.midiState == MidiState.FAILED -> MaterialTheme.colorScheme.error
                on -> LocalLook.current.paintB
                else -> MaterialTheme.colorScheme.onSurfaceVariant
            },
        )
    }
    if (open) {
        AdjustmentsSheet(store, now, onClose = { open = false })
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AdjustmentsSheet(store: Store, now: NowState?, onClose: () -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Adjustments(store, now)
    }
}

/** What the sheet shows. It stays open: these are tried by ear. */
@Composable
internal fun Adjustments(store: Store, now: NowState?) {
    Column(
        Modifier
            .fillMaxWidth()
            .verticalScroll(rememberScrollState())
            .navigationBarsPadding()
            .padding(start = 24.dp, end = 24.dp, bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(stringResource(R.string.adjustments), style = MaterialTheme.typography.titleLarge)

        DropdownRow(
            R.string.speed,
            Speeds.map { it.toString().trimEnd('0').trimEnd('.') + "×" },
            Speeds.indexOf(now?.speed ?: 1f),
        ) { i -> store.send { setSpeed(Speeds[i]) } }
        Column {
            PitchRow(store, now)
            KeepRow(store, now)
        }
        val on = now?.midiMode == true
        DropdownRow(
            R.string.midi_mode,
            listOf(stringResource(R.string.midi_mode_off)) + now?.midiStyles.orEmpty(),
            if (on) now!!.midiStyle.toInt() + 1 else 0,
            enabled = now.canMidiMode,
            note = when {
                now?.hasTrack != true -> null
                now.midi -> R.string.midi_mode_already
                !now.hasNotes -> R.string.midi_mode_no_notes
                on && now.midiState == MidiState.PREPARING -> R.string.midi_mode_preparing
                on && now.midiState == MidiState.FAILED -> R.string.midi_mode_failed
                else -> null
            },
        ) { i ->
            when {
                i > 0 -> store.send { setMidiStyle((i - 1).toUInt()) }
                on -> store.send { toggleMidiMode() }
            }
        }
        EqualizerSection(store, now)
    }
}

/** The equalizer: its switch, and its bands side by side, low to high. */
@Composable
private fun EqualizerSection(store: Store, now: NowState?) {
    val on = now?.eqOn ?: false
    val name = stringResource(R.string.equalizer)
    Column {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(name, Modifier.weight(1f))
            TextButton(onClick = { store.send { resetEq() } }) { Text(stringResource(R.string.eq_flat)) }
            Spacer(Modifier.width(8.dp))
            Switch(on, { v -> store.send { setEqOn(v) } }, Modifier.semantics { contentDescription = name })
        }
        Row(Modifier.fillMaxWidth().graphicsLayer(alpha = if (on) 1f else 0.45f)) {
            now?.eqBands.orEmpty().forEachIndexed { i, band -> EqBar(store, i, band, Modifier.weight(1f)) }
        }
    }
}

/** One band: its gain in dB, a bar from the middle up or down, and its frequency. */
@Composable
private fun EqBar(store: Store, i: Int, band: EqBand, modifier: Modifier) {
    val look = LocalLook.current
    val accent = look.accent
    val paint = look.paintB
    val dim = MaterialTheme.colorScheme.onSurfaceVariant
    val words = MaterialTheme.typography.labelSmall
    val description = stringResource(R.string.eq_band, band.label)
    // Where the finger has the bar: drawn at once, not when the engine has
    // answered.
    var held by remember { mutableStateOf<Int?>(null) }
    val gain = held ?: band.gain
    val text = if (gain > 0) "+$gain" else "$gain".replace('-', '−')
    fun set(db: Int) {
        store.send { setEqBand(i.toUInt(), db) }
    }
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Text(text, style = words, color = if (gain != 0) accent else dim, maxLines = 1)
        Canvas(
            Modifier
                .fillMaxWidth()
                .height(140.dp)
                .padding(vertical = 8.dp)
                .semantics {
                    contentDescription = description
                    stateDescription = "${band.text} dB"
                    progressBarRangeInfo = ProgressBarRangeInfo(band.gain.toFloat(), -12f..12f, 23)
                    setProgress { v ->
                        set(v.roundToInt())
                        true
                    }
                }
                .pointerInput(i) {
                    // (Only a new step is sent.)
                    fun at(y: Float) {
                        val db = (24f * (1f - y / size.height).coerceIn(0f, 1f)).roundToInt() - 12
                        if (db != held) {
                            held = db
                            set(db)
                        }
                    }
                    // (A drag on a bar moves the bar, not the sheet.)
                    detectVerticalDragGestures(
                        onDragStart = { at(it.y) },
                        onDragEnd = { held = null },
                        onDragCancel = { held = null },
                    ) { change, _ ->
                        change.consume()
                        at(change.position.y)
                    }
                }
                .pointerInput(i) {
                    detectTapGestures(
                        onDoubleTap = { set(0) },
                        onTap = { set((24f * (1f - it.y / size.height).coerceIn(0f, 1f)).roundToInt() - 12) },
                    )
                },
        ) {
            val x = size.width / 2
            val middle = size.height / 2
            val y = size.height * (1f - (gain + 12) / 24f)
            val wide = 8.dp.toPx()
            drawLine(Color.White.copy(alpha = 0.1f), Offset(x, 0f), Offset(x, size.height), wide, StrokeCap.Round)
            if (gain != 0) drawLine(paint, Offset(x, middle), Offset(x, y), wide)
            drawLine(accent, Offset(x - 10.dp.toPx(), y), Offset(x + 10.dp.toPx(), y), 6.dp.toPx(), StrokeCap.Round)
        }
        Text(band.label, style = words, color = dim, maxLines = 1)
    }
}

/** What it sets, a word on it, and the choice at the right. */
@Composable
private fun DropdownRow(
    title: Int,
    items: List<String>,
    selected: Int,
    enabled: Boolean = true,
    note: Int? = null,
    onPick: (Int) -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(title))
            if (note != null) {
                Text(
                    stringResource(note),
                    style = MaterialTheme.typography.bodySmall,
                    color = if (note == R.string.midi_mode_failed) MaterialTheme.colorScheme.error
                    else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Spacer(Modifier.width(12.dp))
        Dropdown(items, selected, enabled, Modifier.width(190.dp), wheel = true, onPick = onPick)
    }
}

/** The pitch, stepped by semitones, with a way back to 0. */
@Composable
private fun PitchRow(store: Store, now: NowState?) {
    val pitch = now?.pitch ?: 0
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.pitch), Modifier.weight(1f))
        TextButton(onClick = { store.send { setPitch(0) } }, enabled = pitch != 0) {
            Text(stringResource(R.string.pitch_reset))
        }
        IconButton(onClick = { store.send { setPitch(pitch - 1) } }, enabled = pitch > -12) {
            Icon(ChippyIcons.Minus, stringResource(R.string.pitch_down))
        }
        Column(Modifier.width(72.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Text(
                now?.pitchText ?: "±0",
                style = MaterialTheme.typography.titleLarge,
                color = if (pitch != 0) LocalLook.current.accent else MaterialTheme.colorScheme.onSurface,
            )
            Text(
                stringResource(if (pitch == 1 || pitch == -1) R.string.semitone else R.string.semitones),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        }
        IconButton(onClick = { store.send { setPitch(pitch + 1) } }, enabled = pitch < 12) {
            Icon(ChippyIcons.Plus, stringResource(R.string.pitch_up))
        }
    }
}

/** How the pitch is shifted: what stays where it was. */
@Composable
private fun KeepRow(store: Store, now: NowState?) {
    val formants = now?.keepFormants ?: false
    val highs = now?.keepHighs ?: false
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            stringResource(R.string.pitch_keep),
            Modifier.weight(1f),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        KeepChip(R.string.keep_formants, formants) { store.send { setKeepFormants(!formants) } }
        KeepChip(R.string.keep_highs, highs) { store.send { setKeepHighs(!highs) } }
    }
}

@Composable
private fun KeepChip(name: Int, on: Boolean, onClick: () -> Unit) {
    FilterChip(
        selected = on,
        onClick = onClick,
        label = { Text(stringResource(name), maxLines = 1) },
        // (Brighter than usual, so they don't look disabled.)
        colors = FilterChipDefaults.filterChipColors(labelColor = MaterialTheme.colorScheme.onSurface),
    )
}
