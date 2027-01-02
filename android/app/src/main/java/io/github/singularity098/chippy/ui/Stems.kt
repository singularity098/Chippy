package io.github.singularity098.chippy.ui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.NowState
import io.github.singularity098.chippy.core.StemModelRow
import io.github.singularity098.chippy.core.StemRow
import io.github.singularity098.chippy.core.StemsState

/**
 * Where the instruments of what plays are separated ("GPU" or "CPU"), plain to see. Only for while they
 * are.
 */
@Composable
internal fun DevicePill(device: String, text: String) {
    Text(
        device,
        Modifier
            .background(if (device == "GPU") Color(0xFF4CC97A) else Color(0xFFF0C040), CircleShape)
            .padding(horizontal = 8.dp, vertical = 2.dp)
            .semantics { contentDescription = text },
        color = Color(0xFF101218),
        style = MaterialTheme.typography.labelSmall,
        fontWeight = FontWeight.Bold,
        maxLines = 1,
    )
}

/**
 * Muting instruments from the player: filled with the theme's paint while any is muted, soloed or its
 * fader moved. A tap brings up the list, in a sheet.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MuteInstrumentsButton(store: Store, now: NowState?) {
    val stems = now?.stems ?: return
    var open by rememberSaveable { mutableStateOf(false) }
    val look = LocalLook.current
    val on = stems.anyMuted || stems.partsSet
    // Pulsing while the instruments are being separated.
    val working = stems.anyMuted && !stems.failed && stems.status.isNotEmpty()
    val alpha = if (working) {
        rememberInfiniteTransition(label = "separating")
            .animateFloat(1f, 0.3f, infiniteRepeatable(tween(600), RepeatMode.Reverse), label = "pulse")
            .value
    } else {
        1f
    }
    val name = stringResource(R.string.mute_instruments)
    IconButton(
        onClick = { open = true },
        modifier = Modifier.semantics { stateDescription = stems.text },
    ) {
        Box(
            Modifier
                .size(40.dp)
                .then(
                    when {
                        !on -> Modifier
                        stems.anyMuted && stems.failed -> Modifier.background(MaterialTheme.colorScheme.error, CircleShape)
                        else -> Modifier
                            .shadow(10.dp, CircleShape, ambientColor = look.paintB, spotColor = look.paintB)
                            .background(look.paint(), CircleShape)
                    }
                ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                ChippyIcons.Stems,
                name,
                Modifier.graphicsLayer { this.alpha = alpha },
                tint = if (on) Color.Black else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
    if (open) {
        // The track's own parts are looked for while it is up.
        DisposableEffect(Unit) {
            store.send { setInstrumentsOpen(true) }
            onDispose { store.send { setInstrumentsOpen(false) } }
        }
        // Those first, if it has any to mute, and separating beside them.
        var tab by rememberSaveable { mutableIntStateOf(0) }
        val tabbed = stems.direct != 0.toUByte()
        // It stays open: these are tried by ear.
        ModalBottomSheet(
            onDismissRequest = { open = false },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = MaterialTheme.colorScheme.surfaceContainerLow,
        ) {
            Column(
                Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .navigationBarsPadding()
                    .padding(start = 8.dp, end = 8.dp, bottom = 16.dp),
            ) {
                Text(name, Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.titleLarge)
                if (stems.status.isNotEmpty()) {
                    Text(
                        stems.status,
                        Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (stems.failed) MaterialTheme.colorScheme.error else look.accent,
                    )
                }
                if (tabbed) {
                    PrimaryTabRow(selectedTabIndex = tab, containerColor = Color.Transparent) {
                        listOf(R.string.mute_instruments_own, R.string.mute_instruments_ai).forEachIndexed { i, title ->
                            Tab(selected = tab == i, onClick = { tab = i }, text = { Text(stringResource(title)) })
                        }
                    }
                }
                if (tabbed && tab == 0) {
                    PartsList(store, stems)
                } else {
                    StemsList(
                        store, stems, stems.rows, stems.anyMuted,
                        onToggle = { i -> store.send { toggleStem(i) } },
                        onSolo = { i -> store.send { toggleStemSolo(i) } },
                        onClear = { store.send { clearStems() } },
                        onFader = { i, at -> store.send { setStemFader(i, at) } },
                        onFaderReset = { i -> store.send { resetStemFader(i) } },
                    )
                }
            }
        }
    }
}

/** The track's own parts, to mute and solo: MIDI and tab files, and chiptunes. */
@Composable
private fun PartsList(store: Store, stems: StemsState) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(start = 16.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            stringResource(
                if (stems.direct == 1.toUByte()) R.string.mute_instruments_finding else R.string.mute_instruments_how,
            ),
            Modifier.weight(1f),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        OutlinedButton(onClick = { store.send { clearInstruments() } }, enabled = stems.partsSet) {
            Text(stringResource(R.string.mute_instruments_reset))
        }
    }
    stems.parts.forEachIndexed { i, p ->
        val color = MaterialTheme.colorScheme.onSurface.copy(alpha = if (p.audible) 1f else 0.4f)
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(pathIcon(p.iconLine, p.iconSolid), p.kind, Modifier.size(24.dp), tint = color)
            Text(
                p.name,
                Modifier.weight(1f).padding(start = 12.dp),
                color = color,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // Dimmed where muting isn't heard (drums found across a chip's voices).
            Row(Modifier.alpha(if (p.canMute) 1f else 0.4f)) {
                MixToggle("M", p.muted, Color(0xFFE5484D), stringResource(R.string.tab_mute, p.name)) {
                    store.send { toggleInstrumentMute(i.toUInt()) }
                }
                MixToggle("S", p.soloed, Color(0xFFF0C040), stringResource(R.string.tab_solo, p.name)) {
                    store.send { toggleInstrumentSolo(i.toUInt()) }
                }
            }
        }
    }
}

/** The instruments to mute and solo, and the models that tell them apart. */
@Composable
private fun StemsList(
    store: Store,
    stems: StemsState,
    rows: List<StemRow>,
    any: Boolean,
    onToggle: (UInt) -> Unit,
    onSolo: (UInt) -> Unit,
    onClear: () -> Unit,
    // Their faders, where they have any: how loud each plays.
    onFader: ((UInt, Float) -> Unit)? = null,
    onFaderReset: (UInt) -> Unit = {},
) {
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
        // Everything as it was: greyed while it already is.
        OutlinedButton(onClick = onClear, enabled = any) {
            Text(stringResource(R.string.mute_instruments_reset))
        }
    }
    rows.forEachIndexed { i, row ->
        Row(
            Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(start = 16.dp, end = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(
                pathIcon(row.iconLine, row.iconSolid),
                null,
                Modifier.size(24.dp),
                tint = MaterialTheme.colorScheme.onSurface
                    .copy(alpha = if (stems.ready && row.playing) 1f else 0.4f),
            )
            Text(
                row.name,
                Modifier.weight(1f).padding(start = 12.dp),
                color = MaterialTheme.colorScheme.onSurface
                    .copy(alpha = if (stems.ready && row.playing) 1f else 0.4f),
            )
            MixToggle(
                "M", row.muted, Color(0xFFE5484D),
                stringResource(R.string.tab_mute, row.name), stems.ready,
            ) { onToggle(i.toUInt()) }
            MixToggle(
                "S", row.soloed, Color(0xFFF0C040),
                stringResource(R.string.tab_solo, row.name), stems.ready,
            ) { onSolo(i.toUInt()) }
        }
        if (onFader != null && stems.ready) {
            StemFader(row, { onFader(i.toUInt(), it) }, { onFaderReset(i.toUInt()) })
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

/**
 * Mute Instruments for exports: which are left out, and a list to mute and solo them in, with the models
 * that tell them apart (to download and choose) below ([ExportDialog]).
 */
@Composable
internal fun MuteInstrumentsRow(
    store: Store,
    stems: StemsState,
    rows: List<StemRow>,
    text: String,
    note: String,
    enabled: Boolean = true,
    onToggle: (UInt) -> Unit,
    onSolo: (UInt) -> Unit,
    onClear: () -> Unit,
) {
    val any = rows.any { it.muted || it.soloed }
    var open by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.mute_instruments))
            if (note.isNotEmpty()) {
                Text(
                    note,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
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
                    StemsList(store, stems, rows, any, onToggle, onSolo, onClear)
                }
            }
        }
    }
}

/** How loud an instrument plays, silent to +12 dB; a tap on the level puts it back to 0. */
@Composable
private fun StemFader(row: StemRow, onChange: (Float) -> Unit, onReset: () -> Unit) {
    // Where the finger is, until it lets go: the engine catches up a little later.
    var dragging by remember { mutableStateOf<Float?>(null) }
    val moved = row.level != "0 dB"
    Row(
        Modifier.fillMaxWidth().padding(start = 52.dp, end = 8.dp).alpha(if (row.playing) 1f else 0.4f),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Slider(
            value = dragging ?: row.fader,
            onValueChange = {
                dragging = it
                onChange(it)
            },
            onValueChangeFinished = { dragging = null },
            modifier = Modifier
                .weight(1f)
                .height(36.dp)
                .semantics {
                    contentDescription = row.name
                    stateDescription = row.level
                },
        )
        TextButton(onClick = onReset, enabled = moved, modifier = Modifier.width(80.dp)) {
            Text(row.level, style = MaterialTheme.typography.labelMedium, maxLines = 1)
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
