package io.github.singularity098.chippy.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.PadItem
import io.github.singularity098.chippy.core.PadsState
import kotlin.math.roundToInt

private val DrumPad = Color(0xFF3A2A1A)
private val DrumLit = Color(0xFFF0A040)
private val InstrumentPad = Color(0xFF1A2A3A)
private val InstrumentLit = Color(0xFF50B0F0)

/** A sample being dragged to another pad: from where, and where the finger is (in the dialog). */
private data class Drag(val slot: UInt, val name: String, val kind: UByte, val at: Offset)

/**
 * The sample pads: the samples of the track being exported on banks of 4×4 pads, as on a drum
 * machine (pad 1 at the bottom left). A tap plays a pad at once, several fingers several pads;
 * holding a pad and then dragging it moves its sample to another pad (or, over a bank, to that
 * bank); the ✓ chooses whether it is exported.
 */
@Composable
fun PadsDialog(store: Store, s: PadsState, onExport: () -> Unit) {
    val close = { store.send { closePads() } }
    Dialog(
        onDismissRequest = close,
        properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnClickOutside = false),
    ) {
        Surface(
            Modifier
                .fillMaxSize()
                .systemBarsPadding(),
            color = MaterialTheme.colorScheme.surfaceContainerLow,
        ) {
            // Where the pads and banks are (in the dialog), to tell where a drag ends.
            val padRects = remember { mutableStateMapOf<UInt, Rect>() }
            val bankRects = remember { mutableStateMapOf<Int, Rect>() }
            var origin by remember { mutableStateOf(Offset.Zero) }
            var drag by remember { mutableStateOf<Drag?>(null) }
            val state by rememberUpdatedState(s)

            fun dragTo(at: Offset) {
                val d = drag ?: return
                drag = d.copy(at = at)
                val bank = bankRects.entries.firstOrNull { it.value.contains(at) }?.key
                if (bank != null && bank != state.bank.toInt()) store.send { padBank(bank.toUInt()) }
            }

            fun drop(at: Offset) {
                val d = drag ?: return
                drag = null
                val to = state.pads.firstOrNull { padRects[it.slot]?.contains(at) == true } ?: return
                if (to.slot != d.slot) store.send { padSwap(d.slot, to.slot) }
            }

            Box(
                Modifier
                    .fillMaxSize()
                    .onGloballyPositioned { origin = it.boundsInRoot().topLeft },
            ) {
                Column(
                    Modifier
                        .fillMaxSize()
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        PaintedIcon(ChippyIcons.Pads)
                        Spacer(Modifier.size(10.dp))
                        Text(
                            stringResource(R.string.pads_title, s.title),
                            style = MaterialTheme.typography.titleLarge,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        IconButton(onClick = close) {
                            Icon(ChippyIcons.Close, stringResource(R.string.close))
                        }
                    }
                    if (!s.ready) {
                        Text(
                            s.status,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.fillMaxWidth(),
                            textAlign = TextAlign.Center,
                        )
                        Spacer(Modifier.weight(1f))
                    } else {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            s.banks.forEachIndexed { i, b ->
                                FilterChip(
                                    selected = i == s.bank.toInt(),
                                    onClick = { store.send { padBank(i.toUInt()) } },
                                    label = { Text(b) },
                                    modifier = Modifier
                                        .semantics { contentDescription = "Bank $b" }
                                        .onGloballyPositioned { bankRects[i] = it.boundsInRoot() },
                                )
                            }
                            Spacer(Modifier.weight(1f))
                            TextButton(onClick = { store.send { padsChooseAll(true) } }) {
                                Text(stringResource(R.string.pads_all))
                            }
                            TextButton(onClick = { store.send { padsChooseAll(false) } }) {
                                Text(stringResource(R.string.pads_none))
                            }
                        }
                        BoxWithConstraints(
                            Modifier
                                .fillMaxWidth()
                                .weight(1f),
                            contentAlignment = Alignment.Center,
                        ) {
                            val side = minOf(maxWidth, maxHeight)
                            Column(Modifier.size(side)) {
                                for (row in 0 until 4) {
                                    Row(Modifier.weight(1f)) {
                                        for (col in 0 until 4) {
                                            val i = row * 4 + col
                                            val item = s.pads.getOrNull(i)
                                            Box(
                                                Modifier
                                                    .weight(1f)
                                                    .fillMaxSize()
                                                    .padding(4.dp),
                                            ) {
                                                if (item != null) {
                                                    Pad(
                                                        store = store,
                                                        index = i,
                                                        item = item,
                                                        dragging = drag?.slot == item.slot,
                                                        target = drag != null && drag?.slot != item.slot &&
                                                            padRects[item.slot]?.contains(drag!!.at) == true,
                                                        onPlaced = { padRects[item.slot] = it },
                                                        onDragStart = { at -> drag = Drag(item.slot, item.name, item.kind, at) },
                                                        onDrag = ::dragTo,
                                                        onDrop = ::drop,
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Text(
                            stringResource(R.string.pads_hint),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            s.chosenText,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(onClick = close) { Text(stringResource(R.string.pads_done)) }
                        TextButton(onClick = onExport, enabled = s.ready && s.chosen > 0u) {
                            Text(stringResource(R.string.export))
                        }
                    }
                }
                // The sample being dragged, under the finger.
                drag?.let { d ->
                    val size = padRects.values.firstOrNull()?.let { it.width to it.height } ?: (0f to 0f)
                    val density = LocalDensity.current
                    Box(
                        Modifier
                            .offset {
                                IntOffset(
                                    (d.at.x - origin.x - size.first / 2).roundToInt(),
                                    (d.at.y - origin.y - size.second / 2).roundToInt(),
                                )
                            }
                            .size(with(density) { size.first.toDp() }, with(density) { size.second.toDp() })
                            .alpha(0.85f)
                            .clip(RoundedCornerShape(12.dp))
                            .background(if (d.kind == 1.toUByte()) DrumPad else InstrumentPad)
                            .border(2.dp, LocalLook.current.accent, RoundedCornerShape(12.dp))
                            .padding(6.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(d.name, textAlign = TextAlign.Center, style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        }
    }
}

/** One pad: plays on touch, lit while held; held and then dragged, it moves. */
@Composable
private fun Pad(
    store: Store,
    index: Int,
    item: PadItem,
    dragging: Boolean,
    target: Boolean,
    onPlaced: (Rect) -> Unit,
    onDragStart: (Offset) -> Unit,
    onDrag: (Offset) -> Unit,
    onDrop: (Offset) -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    var lit by remember(item.slot) { mutableStateOf(false) }
    var bounds by remember { mutableStateOf(Rect.Zero) }
    // The gesture outlives a change of bank mid-drag (it is keyed by the pad's place), so it reads
    // what it needs through these.
    val current by rememberUpdatedState(item)
    val place by rememberUpdatedState(bounds)
    val start by rememberUpdatedState(onDragStart)
    val move by rememberUpdatedState(onDrag)
    val end by rememberUpdatedState(onDrop)
    val empty = item.kind == 0.toUByte()
    val drum = item.kind == 1.toUByte()
    val shape = RoundedCornerShape(12.dp)
    Box(
        Modifier
            .fillMaxSize()
            .onGloballyPositioned {
                bounds = it.boundsInRoot()
                onPlaced(bounds)
            }
            .alpha(if (dragging) 0.35f else if (!empty && !item.chosen) 0.45f else 1f)
            .clip(shape)
            .background(
                when {
                    empty -> Color.White.copy(alpha = 0.04f)
                    lit -> if (drum) DrumLit else InstrumentLit
                    else -> if (drum) DrumPad else InstrumentPad
                },
            )
            .border(
                if (target) 2.dp else 1.dp,
                when {
                    target -> LocalLook.current.accent
                    empty -> Color.White.copy(alpha = 0.1f)
                    drum -> DrumLit.copy(alpha = 0.4f)
                    else -> InstrumentLit.copy(alpha = 0.4f)
                },
                shape,
            )
            .pointerInput(index) {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    val p = current
                    if (p.kind == 0.toUByte()) return@awaitEachGesture
                    // The ✓ in the corner chooses, rather than plays.
                    val corner = 40.dp.toPx()
                    if (down.position.x > size.width - corner && down.position.y < corner) return@awaitEachGesture
                    val slot = p.slot
                    store.send { padHit(slot) }
                    haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                    lit = true
                    val origin = place.topLeft
                    var dragging = false
                    var at = down.position
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.firstOrNull { it.id == down.id } ?: break
                        at = change.position
                        if (!change.pressed) break
                        val held = change.uptimeMillis - down.uptimeMillis >= viewConfiguration.longPressTimeoutMillis
                        if (!dragging && held && (at - down.position).getDistance() > viewConfiguration.touchSlop) {
                            dragging = true
                            start(origin + at)
                        }
                        if (dragging) {
                            change.consume()
                            move(origin + at)
                        }
                    }
                    lit = false
                    store.send { padRelease(slot) }
                    if (dragging) end(origin + at)
                }
            },
    ) {
        Text(
            item.label,
            style = MaterialTheme.typography.labelSmall,
            color = if (lit) Color.Black.copy(alpha = 0.7f) else MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier
                .align(Alignment.TopStart)
                .padding(8.dp),
        )
        if (!empty) {
            Text(
                item.name,
                style = MaterialTheme.typography.bodySmall,
                color = if (lit) Color.Black else MaterialTheme.colorScheme.onSurface,
                textAlign = TextAlign.Center,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .align(Alignment.Center)
                    .padding(horizontal = 6.dp),
            )
            // Chosen for export, or not (on top of the pad, so a tap here doesn't play it).
            val tip = stringResource(if (item.chosen) R.string.pads_leave_out else R.string.pads_choose)
            Box(
                Modifier
                    .align(Alignment.TopEnd)
                    .padding(4.dp)
                    .size(32.dp)
                    .clip(CircleShape)
                    .clickable { store.send { padToggle(item.slot) } }
                    .semantics { contentDescription = tip },
                contentAlignment = Alignment.Center,
            ) {
                Box(
                    Modifier
                        .size(22.dp)
                        .clip(CircleShape)
                        .then(
                            if (item.chosen) {
                                Modifier.background(LocalLook.current.accent)
                            } else {
                                Modifier.border(1.5.dp, Color.White.copy(alpha = 0.3f), CircleShape)
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    if (item.chosen) {
                        Icon(ChippyIcons.Check, null, Modifier.size(16.dp), tint = Color.Black)
                    }
                }
            }
        }
    }
}
