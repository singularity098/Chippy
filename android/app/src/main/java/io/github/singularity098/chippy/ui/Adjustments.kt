package io.github.singularity098.chippy.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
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
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.MidiState
import io.github.singularity098.chippy.core.NowState

private val Speeds = listOf(0.25f, 0.5f, 0.75f, 1f, 1.25f, 1.5f, 1.75f, 2f)

/** The track's notes can be found, and it isn't MIDI already. */
private val NowState?.canMidiMode get() = this != null && hasTrack && hasNotes && !midi

/**
 * Adjustments & Effects: everything that changes how the track is played
 * (speed, pitch, muted instruments, MIDI mode, the SoundFont), in one sheet. The button is
 * lit while any of it is on.
 */
@Composable
fun AdjustmentsButton(store: Store, now: NowState?, onOpenSettings: () -> Unit) {
    var open by rememberSaveable { mutableStateOf(false) }
    val midiOn = now.canMidiMode && now?.midiMode == true
    val on = midiOn || (now?.speed ?: 1f) != 1f || (now?.pitch ?: 0) != 0 || now?.stems?.anyMuted == true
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
        AdjustmentsSheet(
            store, now,
            onClose = { open = false },
            onOpenSettings = {
                open = false
                onOpenSettings()
            },
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun AdjustmentsSheet(store: Store, now: NowState?, onClose: () -> Unit, onOpenSettings: () -> Unit) {
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Adjustments(store, now, onOpenSettings)
    }
}

/** What the sheet shows. It stays open: these are tried by ear. */
@Composable
internal fun Adjustments(store: Store, now: NowState?, onOpenSettings: () -> Unit) {
    val settings by store.settings.collectAsStateWithLifecycle()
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
        now?.stems?.let { stems ->
            MuteInstrumentsRow(
                store, stems, stems.rows, stems.text,
                note = stems.status, failed = stems.failed,
                onToggle = { i -> store.send { toggleStem(i) } },
                onSolo = { i -> store.send { toggleStemSolo(i) } },
                onClear = { store.send { clearStems() } },
                onFader = { i, at -> store.send { setStemFader(i, at) } },
                onFaderReset = { i -> store.send { resetStemFader(i) } },
            )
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

        val fonts = settings?.soundfonts.orEmpty()
        if (fonts.size > 1) {
            DropdownRow(R.string.soundfont, fonts, settings?.soundfont ?: -1) { i ->
                store.send { pickSoundfont(i.toUInt()) }
            }
        } else {
            // Only the built-in one.
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stringResource(R.string.soundfont), Modifier.weight(1f))
                TextButton(onClick = onOpenSettings) { Text(stringResource(R.string.choose_soundfont_folder)) }
            }
        }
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
