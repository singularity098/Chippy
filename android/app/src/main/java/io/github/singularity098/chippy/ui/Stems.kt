package io.github.singularity098.chippy.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.StemModelRow
import io.github.singularity098.chippy.core.StemRow
import io.github.singularity098.chippy.core.StemsState

/**
 * Mute Instruments: which are heard, and a list to uncheck them in, with the models that tell them
 * apart (to download and choose) below. For what plays ([Adjustments]) and for exports
 * ([ExportDialog]).
 */
@Composable
internal fun MuteInstrumentsRow(
    store: Store,
    stems: StemsState,
    rows: List<StemRow>,
    text: String,
    note: String,
    failed: Boolean = false,
    enabled: Boolean = true,
    onToggle: (UInt) -> Unit,
    onClear: () -> Unit,
) {
    val any = rows.any { !it.playing }
    var open by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.mute_instruments))
            if (note.isNotEmpty()) {
                Text(
                    note,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
        Spacer(Modifier.width(12.dp))
        Box(Modifier.width(160.dp)) {
            Surface(
                onClick = { open = true },
                enabled = enabled,
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceContainerHigh,
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                modifier = Modifier.fillMaxWidth().height(40.dp),
            ) {
                Row(Modifier.padding(start = 12.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text,
                        Modifier.weight(1f),
                        color = if (any) LocalLook.current.accent else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Icon(ChippyIcons.ChevronDown, null, Modifier.size(18.dp))
                }
            }
            // It stays open: several may be muted.
            DropdownMenu(expanded = open && enabled, onDismissRequest = { open = false }) {
                Column(Modifier.width(300.dp)) {
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(start = 16.dp, end = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            stringResource(if (stems.ready) R.string.mute_instruments_how else R.string.mute_instruments_none),
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        if (any) TextButton(onClick = onClear) { Text(stringResource(R.string.mute_instruments_clear)) }
                    }
                    rows.forEachIndexed { i, row ->
                        Row(
                            Modifier
                                .fillMaxWidth()
                                .height(44.dp)
                                .toggleable(row.playing, stems.ready, Role.Checkbox) { onToggle(i.toUInt()) }
                                .padding(horizontal = 16.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(row.playing, onCheckedChange = null, enabled = stems.ready)
                            Spacer(Modifier.width(12.dp))
                            Text(
                                row.name,
                                color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (stems.ready) 1f else 0.4f),
                            )
                        }
                    }
                    HorizontalDivider(Modifier.padding(vertical = 6.dp))
                    Text(
                        stringResource(R.string.mute_instruments_models),
                        Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    stems.models.forEachIndexed { i, m -> ModelRow(store, i.toUInt(), m) }
                }
            }
        }
    }
}

/** A model: a tap chooses it, or downloads it first. */
@Composable
private fun ModelRow(store: Store, i: UInt, m: StemModelRow) {
    val progress = m.progress
    Column(
        Modifier
            .fillMaxWidth()
            .clickable(enabled = progress == null) { store.send { pickStemModel(i) } }
            .padding(start = 16.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
    ) {
        Row(Modifier.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            if (m.installed) {
                RadioButton(m.chosen, onClick = null)
            } else {
                Icon(ChippyIcons.Export, stringResource(R.string.model_download), Modifier.size(20.dp))
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(m.name, style = MaterialTheme.typography.bodyMedium)
                Text(
                    m.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (m.failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            when {
                progress != null -> {
                    Text("${(progress * 100).toInt()}%", style = MaterialTheme.typography.bodySmall)
                    IconButton(onClick = { store.send { cancelStemModel(i) } }) {
                        Icon(ChippyIcons.Close, stringResource(R.string.cancel), Modifier.size(18.dp))
                    }
                }
                m.installed -> IconButton(onClick = { store.send { deleteStemModel(i) } }) {
                    Icon(ChippyIcons.Trash, stringResource(R.string.model_delete), Modifier.size(18.dp))
                }
                else -> Text(m.size, Modifier.padding(end = 12.dp), style = MaterialTheme.typography.bodySmall)
            }
        }
        if (progress != null) {
            LinearProgressIndicator(progress = { progress }, Modifier.fillMaxWidth().padding(end = 12.dp))
        }
    }
}
