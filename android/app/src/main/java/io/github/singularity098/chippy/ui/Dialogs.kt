package io.github.singularity098.chippy.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.ExportFormat
import io.github.singularity098.chippy.core.ExportState
import io.github.singularity098.chippy.core.TrackInfo

/**
 * Exporting playlist tracks to WAV, FLAC, MP3 or Opus files, their notes to MIDI, sheet music or
 * tab, or the samples they play to WAV files.
 */
@Composable
fun ExportDialog(store: Store, state: ExportState?, onPickFolder: () -> Unit, onClose: () -> Unit) {
    val s = state ?: return
    AlertDialog(
        // Exporting goes on with the dialog closed; it says when done.
        onDismissRequest = onClose,
        icon = { PaintedIcon(ChippyIcons.Export) },
        title = { Text(stringResource(R.string.export_title, s.what)) },
        text = {
            // Scrolls, so the fields lower down can be reached (and stay in
            // view above the keyboard) on a short screen.
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                // The sound, or the notes (MIDI, sheet music or tab).
                val notes = listOf(ExportFormat.MIDI, ExportFormat.MUSIC_XML, ExportFormat.GUITAR_PRO)
                val sampleFormats = listOf(ExportFormat.SAMPLES, ExportFormat.XPN, ExportFormat.SF2)
                val rows = listOf(
                    listOf(
                        ExportFormat.WAV to "WAV", ExportFormat.FLAC to "FLAC",
                        ExportFormat.MP3 to "MP3", ExportFormat.OPUS to "Opus",
                    ),
                    listOf(
                        ExportFormat.MIDI to "MIDI", ExportFormat.MUSIC_XML to "MusicXML",
                        ExportFormat.GUITAR_PRO to "Guitar Pro",
                    ),
                    listOf(
                        ExportFormat.SAMPLES to stringResource(R.string.export_samples),
                        ExportFormat.XPN to stringResource(R.string.export_xpn),
                        ExportFormat.SF2 to stringResource(R.string.export_sf2),
                    ),
                )
                for (formats in rows) {
                    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                        formats.forEachIndexed { i, (f, label) ->
                            SegmentedButton(
                                selected = s.format == f,
                                onClick = { store.send { setExportFormat(f) } },
                                shape = SegmentedButtonDefaults.itemShape(i, formats.size),
                                enabled = !s.running && (f !in notes || s.midiOk) &&
                                    (f !in sampleFormats || s.samplesOk),
                                icon = {},
                            ) { Text(label, maxLines = 1) }
                        }
                    }
                }
                Text(s.formatDetail, style = MaterialTheme.typography.bodyMedium)
                if (s.format in notes && s.midiNote.isNotEmpty()) {
                    Text(
                        s.midiNote,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (s.format == ExportFormat.XPN) {
                    // A new expansion, or one in the folder to add to.
                    Text(stringResource(R.string.export_xpn_into))
                    Row(
                        Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FilterChip(
                            selected = s.xpnInto.isEmpty(),
                            onClick = { store.send { setExportXpnInto("") } },
                            enabled = !s.running,
                            label = { Text(stringResource(R.string.export_xpn_new)) },
                        )
                        for (name in s.xpnFiles) {
                            FilterChip(
                                selected = s.xpnInto == name,
                                onClick = { store.send { setExportXpnInto(name) } },
                                enabled = !s.running,
                                label = { Text(name, maxLines = 1) },
                            )
                        }
                    }
                    Text(
                        s.xpnDetail,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    // The names: blank for the defaults, shown as hints.
                    if (s.xpnInto.isEmpty()) {
                        var name by remember(s.what) { mutableStateOf(s.xpnName) }
                        OutlinedTextField(
                            value = name,
                            onValueChange = { name = it; store.send { setExportXpnName(it) } },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !s.running,
                            singleLine = true,
                            label = { Text(stringResource(R.string.export_xpn_name)) },
                            placeholder = { Text(s.xpnNameDefault, maxLines = 1) },
                            suffix = { Text(".xpn") },
                        )
                    }
                    if (s.xpnOne) {
                        var program by remember(s.what) { mutableStateOf(s.xpnProgram) }
                        OutlinedTextField(
                            value = program,
                            onValueChange = { program = it; store.send { setExportXpnProgram(it) } },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !s.running,
                            singleLine = true,
                            label = { Text(stringResource(R.string.export_xpn_program)) },
                            placeholder = { Text(s.xpnProgramDefault, maxLines = 1) },
                        )
                    }
                }
                if (s.format == ExportFormat.SF2) {
                    // A new SoundFont, or one in the folder to add to.
                    Text(stringResource(R.string.export_sf2_into))
                    Row(
                        Modifier.horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        FilterChip(
                            selected = s.sf2Into.isEmpty(),
                            onClick = { store.send { setExportSf2Into("") } },
                            enabled = !s.running,
                            label = { Text(stringResource(R.string.export_xpn_new)) },
                        )
                        for (name in s.sf2Files) {
                            FilterChip(
                                selected = s.sf2Into == name,
                                onClick = { store.send { setExportSf2Into(name) } },
                                enabled = !s.running,
                                label = { Text(name, maxLines = 1) },
                            )
                        }
                    }
                    Text(
                        s.sf2Detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (s.sf2Into.isEmpty() && s.sf2Games > 1u) {
                        SwitchRow(
                            stringResource(R.string.export_sf2_combine),
                            if (s.sf2Combine) {
                                stringResource(R.string.export_sf2_combined, s.sf2Games.toInt())
                            } else {
                                stringResource(R.string.export_sf2_each, s.sf2Games.toInt())
                            },
                            s.sf2Combine, !s.running,
                        ) { v -> store.send { setExportSf2Option("combine", v) } }
                    }
                    if (s.sf2Into.isEmpty() && (s.sf2Games <= 1u || s.sf2Combine)) {
                        var name by remember(s.what) { mutableStateOf(s.sf2Name) }
                        OutlinedTextField(
                            value = name,
                            onValueChange = { name = it; store.send { setExportSf2Name(it) } },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !s.running,
                            singleLine = true,
                            label = { Text(stringResource(R.string.export_xpn_name)) },
                            placeholder = { Text(s.sf2NameDefault, maxLines = 1) },
                            suffix = { Text(".sf2") },
                        )
                    }
                    SwitchRow(
                        stringResource(R.string.export_sf2_kits),
                        stringResource(if (s.sf2KitPerTrack) R.string.export_sf2_kits_on else R.string.export_sf2_kits_off),
                        s.sf2KitPerTrack, !s.running,
                    ) { v -> store.send { setExportSf2Option("kits", v) } }
                    SwitchRow(
                        stringResource(R.string.export_sf2_midi),
                        stringResource(R.string.export_sf2_midi_detail),
                        s.sf2Midi, !s.running && s.midiOk,
                    ) { v -> store.send { setExportSf2Option("midi", v) } }
                    Text(
                        stringResource(R.string.export_sf2_about),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (s.format in sampleFormats) {
                    if (s.samplesNote.isNotEmpty()) {
                        Text(
                            s.samplesNote,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                if (s.format == ExportFormat.SAMPLES) {
                    Text(stringResource(R.string.sample_rate))
                    // Native, then the standard rates, two rows of three.
                    for (row in s.sampleRates.withIndex().chunked(3)) {
                        SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                            row.forEachIndexed { i, (index, label) ->
                                SegmentedButton(
                                    selected = s.sampleRate.toInt() == index,
                                    onClick = { store.send { setExportSampleRate(index.toUInt()) } },
                                    shape = SegmentedButtonDefaults.itemShape(i, row.size),
                                    enabled = !s.running,
                                    icon = {},
                                ) { Text(label, maxLines = 1) }
                            }
                        }
                    }
                    Text(
                        stringResource(
                            if (s.sampleRate == 0u) R.string.sample_rate_native else R.string.sample_rate_resampled,
                        ),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                if (s.format in sampleFormats) {
                    // The pads: play the samples, arrange them and choose which to export.
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            if (s.padsOk) {
                                if (s.padsNote.isEmpty()) stringResource(R.string.pads_open_hint) else stringResource(R.string.pads_note, s.padsNote)
                            } else {
                                stringResource(R.string.pads_needs_one)
                            },
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Spacer(Modifier.width(8.dp))
                        OutlinedButton(onClick = { store.send { openPads() } }, enabled = s.padsOk && !s.running) {
                            Text(stringResource(R.string.pads_open))
                        }
                    }
                }
                if (s.format == ExportFormat.MP3 || s.format == ExportFormat.OPUS) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.bitrate), Modifier.weight(1f))
                        Stepper("${s.bitrate} kbps", { d -> store.send { stepExportBitrate(d) } }, stringResource(R.string.bitrate))
                    }
                }
                if (s.format != ExportFormat.SF2 || s.sf2Into.isEmpty()) Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.export_folder))
                        Text(
                            s.folder.ifEmpty { stringResource(R.string.none_chosen) },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Spacer(Modifier.width(8.dp))
                    OutlinedButton(onClick = onPickFolder, enabled = !s.running) {
                        Text(stringResource(R.string.choose))
                    }
                }
                if (s.running || s.status.isNotEmpty()) {
                    LinearProgressIndicator(
                        progress = { s.progress },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Text(s.status, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            if (s.running) {
                TextButton(onClick = { store.send { cancelExport() } }) { Text(stringResource(R.string.cancel)) }
            } else {
                TextButton(onClick = { store.send { startExport() } }, enabled = s.folder.isNotEmpty()) {
                    Text(stringResource(R.string.export))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onClose) {
                Text(stringResource(if (s.running) R.string.hide else R.string.close))
            }
        },
    )
}

/** A switch with what it does, and what it does now, beside it. */
@Composable
private fun SwitchRow(label: String, detail: String, on: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(label)
            Text(
                detail,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Spacer(Modifier.width(8.dp))
        Switch(checked = on, onCheckedChange = onChange, enabled = enabled)
    }
}

/** A track's properties, from its tags and its file. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InfoSheet(info: TrackInfo, onClose: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    ModalBottomSheet(
        onDismissRequest = onClose,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = false),
        containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
    ) {
        Row(
            Modifier.padding(horizontal = 24.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(info.title, style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            TextButton(onClick = {
                clipboard.setText(AnnotatedString(info.fields.joinToString("\n") { "${it.label}: ${it.value}" }))
            }) { Text(stringResource(R.string.copy_all)) }
        }
        SelectionContainer {
            LazyColumn(
                Modifier
                    .fillMaxWidth()
                    .navigationBarsPadding(),
            ) {
                items(info.fields) { f ->
                    Column(Modifier.padding(horizontal = 24.dp, vertical = 8.dp)) {
                        Text(
                            f.label,
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Text(f.value, style = MaterialTheme.typography.bodyLarge)
                    }
                }
            }
        }
    }
}
