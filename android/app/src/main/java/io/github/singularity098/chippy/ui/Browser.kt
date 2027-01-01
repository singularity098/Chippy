package io.github.singularity098.chippy.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.TextRange
import androidx.compose.material3.Surface
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.ui.semantics.Role
import androidx.compose.material3.Switch
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.singularity098.chippy.R
import io.github.singularity098.chippy.Store
import io.github.singularity098.chippy.core.BrowserState
import io.github.singularity098.chippy.core.Crumb
import io.github.singularity098.chippy.core.Download
import io.github.singularity098.chippy.core.FileItem
import io.github.singularity098.chippy.core.FileKind
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

private fun FileKind.icon(): ImageVector = when (this) {
    FileKind.FOLDER -> ChippyIcons.Folder
    FileKind.ARCHIVE -> ChippyIcons.Archive
    FileKind.AUDIO, FileKind.TRACK -> ChippyIcons.Note
    FileKind.MULTI_TRACK -> ChippyIcons.Disc
    FileKind.PLAYLIST -> ChippyIcons.Queue
    FileKind.IMAGE -> ChippyIcons.Image
    FileKind.OTHER -> ChippyIcons.File
}

private val FileKind.opens: Boolean
    get() = this == FileKind.FOLDER || this == FileKind.ARCHIVE || this == FileKind.MULTI_TRACK ||
        this == FileKind.PLAYLIST

/** Asks for the web address of a file to play, or of a page that plays something. */
@Composable
private fun UrlDialog(host: Host, onOpen: (String) -> Unit, onClose: () -> Unit) {
    var address by rememberSaveable { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = onClose,
        icon = { PaintedIcon(ChippyIcons.Link) },
        title = { Text(stringResource(R.string.open_url)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                OutlinedTextField(
                    value = address,
                    onValueChange = { address = it },
                    placeholder = { Text(stringResource(R.string.open_url_hint)) },
                    supportingText = { Text(stringResource(R.string.open_url_detail)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions(onGo = { if (address.isNotBlank()) onOpen(address) }),
                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                )
                val signedIn = host.cookies.isNotEmpty()
                val switch = { on: Boolean -> if (on) host.pickCookies() else host.cookies = "" }
                Row(
                    Modifier
                        .fillMaxWidth()
                        .padding(top = 8.dp)
                        .toggleable(signedIn, role = Role.Switch, onValueChange = switch),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(stringResource(R.string.use_cookies), style = MaterialTheme.typography.bodyLarge)
                        Text(stringResource(R.string.use_cookies_detail), style = MaterialTheme.typography.bodySmall)
                    }
                    Switch(checked = signedIn, onCheckedChange = null)
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { onOpen(address) }, enabled = address.isNotBlank()) {
                Text(stringResource(R.string.open))
            }
        },
        dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) } },
    )
}

/** A file on its way from the web, and how much of it has come: in the browser, and (larger) in the player. */
@Composable
internal fun DownloadRow(
    d: Download,
    modifier: Modifier = Modifier.padding(start = 16.dp, end = 4.dp),
    style: TextStyle = MaterialTheme.typography.bodyMedium,
    onStop: () -> Unit,
) {
    Row(
        modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                d.text,
                style = style,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            val bar = Modifier.fillMaxWidth().padding(top = 6.dp)
            val progress = d.progress
            if (progress != null) LinearProgressIndicator(progress = { progress }, modifier = bar)
            else LinearProgressIndicator(modifier = bar)
        }
        IconButton(onClick = onStop) {
            Icon(ChippyIcons.Close, stringResource(R.string.stop_download))
        }
    }
}

/** Ctrl+F on a keyboard: the browser is opened and its search box typed in. */
object Find {
    var wanted by mutableStateOf(false)
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun BrowserScreen(
    store: Store,
    state: BrowserState?,
    host: Host,
    onClose: () -> Unit,
    onExport: (List<Int>) -> Unit,
) {
    // Folders opened since the browser came in: Back retraces them, then
    // closes the browser.
    var depth by rememberSaveable { mutableIntStateOf(0) }
    // The one box searches, or (by the button beside search's) narrows what
    // is listed.
    var filtering by rememberSaveable { mutableStateOf(false) }
    // What narrows this folder, and what is searched for below it.
    var text by rememberSaveable { mutableStateOf("") }
    var words by rememberSaveable { mutableStateOf("") }
    val settings by store.settings.collectAsStateWithLifecycle()
    var askUrl by rememberSaveable { mutableStateOf(false) }
    // Rows picked with a long press (taps then pick more): played or
    // added to the playlist together.
    var picked by remember { mutableStateOf(emptySet<Int>()) }
    val picking = picked.isNotEmpty()
    val focus = LocalFocusManager.current
    val haptics = LocalHapticFeedback.current
    val listState = rememberLazyListState()
    var refreshing by remember { mutableStateOf(false) }

    fun navigated() {
        depth++
        text = ""
        words = ""
        focus.clearFocus()
    }

    BackHandler {
        when {
            picking -> picked = emptySet()
            text.isNotEmpty() || words.isNotEmpty() -> {
                text = ""
                words = ""
                store.send {
                    setSearch("")
                    setFilter("")
                }
            }
            depth > 0 -> {
                depth--
                store.send { goBack() }
            }
            else -> onClose()
        }
    }

    // Another folder: to its top, or to the entry to show. (Listing
    // another folder also empties the field, as the engine does.)
    LaunchedEffect(state?.serial) {
        picked = emptySet()
        val s = state ?: return@LaunchedEffect
        if (s.filter.isEmpty()) text = ""
        if (s.search.isEmpty()) words = ""
        if (s.selected >= 0) listState.scrollToItem((s.selected - 2).coerceAtLeast(0))
        else listState.scrollToItem(0)
    }

    // Another filter or search lists other rows: what was picked goes.
    LaunchedEffect(state?.filter, state?.search) { picked = emptySet() }

    if (askUrl) {
        UrlDialog(
            host,
            onOpen = { address ->
                askUrl = false
                // (For this address only.)
                val cookies = host.cookies
                host.cookies = ""
                store.send { openUrl(address, cookies) }
                // The player shows how it is getting on.
                onClose()
            },
            onClose = {
                askUrl = false
                host.cookies = ""
            },
        )
    }

    val scrollBehavior = TopAppBarDefaults.pinnedScrollBehavior()
    Scaffold(
        modifier = Modifier.nestedScroll(scrollBehavior.nestedScrollConnection),
        containerColor = MaterialTheme.colorScheme.surface,
        topBar = {
            if (picking) {
                val items = state?.items.orEmpty()
                TopAppBar(
                    scrollBehavior = scrollBehavior,
                    colors = TopAppBarDefaults.topAppBarColors(
                        containerColor = MaterialTheme.colorScheme.secondaryContainer,
                        scrolledContainerColor = MaterialTheme.colorScheme.secondaryContainer,
                    ),
                    navigationIcon = {
                        IconButton(onClick = { picked = emptySet() }) {
                            Icon(ChippyIcons.Close, stringResource(R.string.stop_selecting))
                        }
                    },
                    title = { Text(stringResource(R.string.n_selected, picked.size)) },
                    actions = {
                        IconButton(onClick = {
                            picked = items.indices.filter { items[it].kind.pickable }.toSet()
                        }) {
                            Icon(ChippyIcons.Check, stringResource(R.string.select_all))
                        }
                        IconButton(onClick = {
                            val rows = picked.sorted().map { it.toUInt() }
                            picked = emptySet()
                            store.send { playMany(rows) }
                        }) {
                            Icon(ChippyIcons.Play, stringResource(R.string.play))
                        }
                        IconButton(onClick = {
                            val rows = picked.sorted().map { it.toUInt() }
                            picked = emptySet()
                            store.send { addManyToPlaylist(rows) }
                        }) {
                            Icon(ChippyIcons.Queue, stringResource(R.string.add_to_playlist))
                        }
                        // A folder's music (below it too), a game's songs:
                        // to audio files, the notes, a SoundFont...
                        IconButton(onClick = {
                            val rows = picked.sorted()
                            picked = emptySet()
                            onExport(rows)
                        }) {
                            Icon(ChippyIcons.Export, stringResource(R.string.export))
                        }
                    },
                )
            } else TopAppBar(
                scrollBehavior = scrollBehavior,
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = MaterialTheme.colorScheme.surface,
                    scrolledContainerColor = MaterialTheme.colorScheme.surfaceContainer,
                ),
                navigationIcon = {
                    // (Where the player's button is, which opened this.)
                    IconButton(onClick = onClose) {
                        Icon(ChippyIcons.SidePanelClose, stringResource(R.string.close_browser))
                    }
                },
                title = {
                    Column {
                        Text(state?.title ?: "", maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            state?.status ?: "",
                            style = MaterialTheme.typography.bodySmall,
                            color = if (state?.statusError == true) MaterialTheme.colorScheme.error
                            else MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                },
                actions = {
                    IconButton(onClick = { askUrl = true }) {
                        Icon(ChippyIcons.Link, stringResource(R.string.open_url))
                    }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding),
        ) {
            state?.download?.let { d -> DownloadRow(d) { store.send { cancelUrl() } } }

            // Where to go, and what is shown.
            Row(Modifier.padding(horizontal = 8.dp)) {
                IconButton(
                    onClick = { depth = (depth - 1).coerceAtLeast(0); store.send { goBack() } },
                    enabled = state?.canBack == true,
                ) { Icon(ChippyIcons.Back, stringResource(R.string.back)) }
                IconButton(
                    onClick = { depth++; store.send { goForward() } },
                    enabled = state?.canForward == true,
                ) { Icon(ChippyIcons.Forward, stringResource(R.string.forward)) }
                IconButton(onClick = { navigated(); store.send { goUp() } }, enabled = state?.canUp == true) {
                    Icon(ChippyIcons.Up, stringResource(R.string.up))
                }
                IconButton(onClick = { store.send { refresh() } }) {
                    Icon(ChippyIcons.Refresh, stringResource(R.string.refresh))
                }
                IconButton(onClick = { navigated(); store.send { goHome() } }) {
                    Icon(ChippyIcons.Home, stringResource(R.string.home))
                }
                val all = settings?.showAll == true
                IconButton(onClick = { store.send { setFlag("show-all", !all) } }) {
                    Icon(
                        ChippyIcons.Eye,
                        stringResource(if (all) R.string.show_music_only else R.string.show_all),
                        tint = if (all) LocalLook.current.paintB else LocalContentColor.current,
                    )
                }
            }

            // A network share being asked (its disks may have to spin up).
            if (state?.waiting == true) LinearProgressIndicator(Modifier.fillMaxWidth())

            // The music folders, to switch between.
            val dirs = state?.musicDirs.orEmpty()
            if (dirs.isNotEmpty()) {
                LazyRow(
                    contentPadding = PaddingValues(horizontal = 16.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    itemsIndexed(dirs) { i, d ->
                        FilterChip(
                            selected = d.current,
                            onClick = { navigated(); store.send { goMusicDir(i.toUInt()) } },
                            label = { Text(d.label) },
                            leadingIcon = if (d.remote) {
                                { Icon(ChippyIcons.Network, null, Modifier.size(FilterChipDefaults.IconSize)) }
                            } else if (d.home) {
                                { Icon(ChippyIcons.Home, null, Modifier.size(FilterChipDefaults.IconSize)) }
                            } else null,
                        )
                    }
                }
            }

            PathBar(
                state?.crumbs.orEmpty(),
                onGo = { navigated(); store.send { goPath(it) } },
                complete = { typed ->
                    withContext(Dispatchers.IO) { runCatching { store.engine?.complete(typed) }.getOrNull().orEmpty() }
                },
            )

            // Search looks through the whole music folder the shown one is
            // in; Filter narrows what is listed (search results too).
            val place = state?.searchPlace.orEmpty()
            SearchBox(
                value = if (filtering) text else words,
                hint = when {
                    filtering && state?.inResults == true -> stringResource(R.string.filter_results)
                    filtering -> stringResource(R.string.filter_folder)
                    place.isEmpty() -> stringResource(R.string.search_below)
                    else -> stringResource(R.string.search_in, place)
                },
                filtering = filtering,
                onMode = { filter ->
                    // (The filter doesn't stay on unseen.)
                    if (!filter && text.isNotEmpty()) {
                        text = ""
                        store.send { setFilter("") }
                    }
                    filtering = filter
                },
                onDone = {
                    if (!filtering) store.send { runSearch() }
                    focus.clearFocus()
                },
            ) {
                if (filtering) {
                    text = it
                    store.send { setFilter(it) }
                } else {
                    words = it
                    store.send { setSearch(it) }
                }
            }

            PullToRefreshBox(
                isRefreshing = refreshing,
                onRefresh = {
                    refreshing = true
                    store.send { refresh() }
                },
                modifier = Modifier.weight(1f),
            ) {
                LaunchedEffect(refreshing) {
                    if (refreshing) {
                        delay(400)
                        refreshing = false
                    }
                }
                val items = state?.items.orEmpty()
                if (items.isEmpty() && state != null) {
                    Box(Modifier.fillMaxSize()) {
                        EmptyMessage(
                            if (state.inResults) ChippyIcons.Search else ChippyIcons.Folder,
                            when {
                                state.inResults && state.searching -> stringResource(R.string.searching)
                                state.inResults && state.searchPlace.isEmpty() -> stringResource(R.string.nothing_found)
                                state.inResults -> stringResource(R.string.nothing_found_in, state.searchPlace)
                                state.filter.isNotEmpty() -> stringResource(R.string.nothing_matches, state.filter)
                                state.statusError -> state.status
                                state.waiting -> stringResource(R.string.asking_share)
                                else -> stringResource(R.string.nothing_here)
                            },
                            if (state.statusError || state.waiting || state.inResults || state.filter.isNotEmpty()) ""
                            else stringResource(R.string.nothing_here_hint),
                        )
                    }
                } else {
                    LazyColumn(
                        state = listState,
                        contentPadding = PaddingValues(bottom = 24.dp),
                        modifier = Modifier.fillMaxSize(),
                    ) {
                        itemsIndexed(items, key = { i, it -> "${state?.serial}:$i:${it.stem}" }) { i, item ->
                            FileRow(
                                item,
                                selected = i == state?.selected,
                                picked = i in picked,
                                onTap = {
                                    when {
                                        picking && item.kind.pickable ->
                                            picked = if (i in picked) picked - i else picked + i
                                        picking -> {}
                                        else -> {
                                            if (item.kind.opens) navigated()
                                            store.send { activate(i.toUInt()) }
                                        }
                                    }
                                },
                                onLongPress = {
                                    if (item.kind.pickable) {
                                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                        picked = if (i in picked) picked - i else picked + i
                                    }
                                },
                            )
                        }
                    }
                }
            }
        }
    }
}

// Rows a long press can pick: music, and what holds music.
private val FileKind.pickable: Boolean
    get() = opens || this == FileKind.AUDIO || this == FileKind.TRACK

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FileRow(
    item: FileItem,
    selected: Boolean,
    picked: Boolean,
    onTap: () -> Unit,
    onLongPress: () -> Unit,
) {
    val look = LocalLook.current
    val playable = item.kind == FileKind.AUDIO || item.kind == FileKind.TRACK || item.kind == FileKind.MULTI_TRACK
    ListItem(
        modifier = Modifier
            .combinedClickable(onClick = onTap, onLongClick = onLongPress)
            .then(
                when {
                    picked -> Modifier.background(look.paintB.copy(alpha = 0.24f))
                    selected -> Modifier.background(look.paintB.copy(alpha = 0.10f))
                    else -> Modifier
                }
            ),
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        leadingContent = {
            Box(
                Modifier
                    .size(40.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(
                        if (picked) look.paintA else MaterialTheme.colorScheme.surfaceContainerHigh
                    ),
                contentAlignment = Alignment.Center,
            ) {
                when {
                    picked -> Icon(
                        ChippyIcons.Check, null, Modifier.size(22.dp),
                        tint = MaterialTheme.colorScheme.surface,
                    )
                    item.playing ->
                        PaintedIcon(ChippyIcons.Bars, Modifier.size(22.dp), stringResource(R.string.playing))
                    else -> Icon(
                        item.kind.icon(), null, Modifier.size(22.dp),
                        tint = if (item.kind.opens || playable) look.paintA
                        else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        },
        headlineContent = {
            Text(
                item.stem,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                color = if (item.playing) look.accent else MaterialTheme.colorScheme.onSurface,
            )
        },
        supportingContent = if (item.detail.isNotEmpty()) {
            { Text(item.detail, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        } else null,
        trailingContent = if (item.ext.isNotEmpty()) {
            {
                Text(
                    item.ext.uppercase(),
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        } else null,
    )
}

/**
 * The one-line box to search or filter by: a button for each side by side at
 * its left (the one in use lit), and one that empties it. A tap in a box left empty searches.
 */
@Composable
private fun SearchBox(
    value: String,
    hint: String,
    filtering: Boolean,
    onMode: (filter: Boolean) -> Unit,
    onDone: () -> Unit,
    onChange: (String) -> Unit,
) {
    val field = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    var focused by remember { mutableStateOf(false) }

    // Ctrl+F: to searching, and typing.
    LaunchedEffect(Find.wanted) {
        if (!Find.wanted) return@LaunchedEffect
        onMode(false)
        // (Once the box is searching again, and laid out.)
        withFrameNanos { }
        field.requestFocus()
        keyboard?.show()
        Find.wanted = false
    }
    // Left empty (also by going to another folder), it searches again.
    LaunchedEffect(focused, value) {
        if (!focused && filtering && value.isEmpty()) onMode(false)
    }

    @Composable
    fun ModeButton(filter: Boolean) {
        IconButton(
            onClick = {
                onMode(filter)
                field.requestFocus()
                keyboard?.show()
            },
        ) {
            Icon(
                if (filter) ChippyIcons.Filter else ChippyIcons.Search,
                stringResource(if (filter) R.string.filter else R.string.search),
                tint = if (filter == filtering) {
                    MaterialTheme.colorScheme.primary
                } else {
                    MaterialTheme.colorScheme.onSurfaceVariant
                },
            )
        }
    }

    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        placeholder = { Text(hint, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = {
            Row(Modifier.padding(start = 4.dp)) {
                ModeButton(filter = false)
                ModeButton(filter = true)
            }
        },
        trailingIcon = if (value.isNotEmpty()) {
            { IconButton(onClick = { onChange("") }) { Icon(ChippyIcons.Close, stringResource(R.string.clear)) } }
        } else null,
        singleLine = true,
        keyboardOptions = KeyboardOptions(imeAction = if (filtering) ImeAction.Done else ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { onDone() }, onDone = { onDone() }),
        shape = RoundedCornerShape(28.dp),
        colors = OutlinedTextFieldDefaults.colors(
            unfocusedBorderColor = MaterialTheme.colorScheme.outlineVariant,
            unfocusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
            focusedContainerColor = MaterialTheme.colorScheme.surfaceContainerLow,
        ),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 2.dp)
            .focusRequester(field)
            .onFocusChanged { focused = it.isFocused },
    )
}

/**
 * The folder's path: a tap on one of its levels goes there; one beside them,
 * or on the pencil, has it typed as text.
 */
@Composable
private fun PathBar(
    levels: List<Crumb>,
    // To a level, or to what was typed.
    onGo: (String) -> Unit,
    // How what is typed can be finished: folders, each ending in "/".
    complete: suspend (String) -> List<String>,
) {
    val path = levels.lastOrNull()?.path.orEmpty()
    // What is being typed (none: the levels are shown).
    var edited by remember(path) { mutableStateOf<TextFieldValue?>(null) }
    val focus = remember { FocusRequester() }
    val manager = LocalFocusManager.current
    fun edit() {
        // (At its end, so that what is typed next is a folder in it.)
        val start = path.trimEnd('/') + "/"
        edited = TextFieldValue(start, TextRange(start.length))
    }
    fun done() {
        edited = null
        manager.clearFocus()
    }
    val margins = Modifier.fillMaxWidth().padding(horizontal = 12.dp)
    val value = edited
    if (value != null) {
        BackHandler { done() }
        LaunchedEffect(Unit) { focus.requestFocus() }
        var suggestions by remember { mutableStateOf(emptyList<String>()) }
        LaunchedEffect(value.text) {
            // (Not before anything is changed, nor at every letter.)
            suggestions = if (value.text == path) {
                emptyList()
            } else {
                delay(150)
                complete(value.text)
            }
        }
        OutlinedTextField(
            value,
            { edited = it },
            margins.focusRequester(focus),
            singleLine = true,
            trailingIcon = { IconButton(onClick = ::done) { Icon(ChippyIcons.Close, "Leave the path as it was") } },
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = {
                done()
                onGo(value.text)
            }),
        )
        suggestions.forEach { s ->
            Text(
                s,
                margins
                    .clickable { edited = TextFieldValue(s, TextRange(s.length)) }
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                style = MaterialTheme.typography.bodyMedium,
                // (Not cut off: its end is what tells them apart.)
            )
        }
        return
    }
    val scroll = rememberScrollState()
    // The deepest levels stay in view.
    LaunchedEffect(levels, scroll.maxValue) { scroll.scrollTo(scroll.maxValue) }
    Surface(
        onClick = ::edit,
        modifier = margins,
        shape = MaterialTheme.shapes.medium,
        color = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                Modifier.weight(1f).horizontalScroll(scroll).padding(start = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                levels.forEachIndexed { i, level ->
                    if (i > 0) Text("/", color = MaterialTheme.colorScheme.outline)
                    Text(
                        level.label,
                        Modifier.clickable { onGo(level.path) }.padding(horizontal = 8.dp, vertical = 10.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (i == levels.lastIndex) {
                            MaterialTheme.colorScheme.onSurface
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                        maxLines = 1,
                    )
                }
            }
            IconButton(onClick = ::edit) { Icon(ChippyIcons.Pencil, "Edit the path", Modifier.size(20.dp)) }
        }
    }
}
