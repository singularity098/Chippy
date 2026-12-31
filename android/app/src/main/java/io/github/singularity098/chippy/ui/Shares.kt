package io.github.singularity098.chippy.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import io.github.singularity098.chippy.R
import kotlinx.coroutines.launch

/** What a [ShareDialog] starts out with. */
data class ShareRequest(
    /** "": one to add, whose address is asked for too. */
    val address: String = "",
    val user: String = "",
    /** Why a login is asked for, in the server's words. */
    val reason: String = "",
)

/**
 * Asks for a network share to add, or for the login of one. [onOpen] signs
 * in, and gives back what went wrong; the dialog stays up until it works.
 */
@Composable
fun ShareDialog(
    request: ShareRequest,
    onOpen: suspend (address: String, user: String, password: String) -> String?,
    onClose: () -> Unit,
) {
    val adding = request.address.isEmpty()
    var address by rememberSaveable { mutableStateOf(request.address) }
    var user by rememberSaveable { mutableStateOf(request.user) }
    // (Not kept through the app being put away: that is written to disk.)
    var password by remember { mutableStateOf("") }
    var shown by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf(request.reason) }
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }

    fun open() {
        if (busy || address.isBlank()) return
        busy = true
        error = ""
        scope.launch {
            val wrong = onOpen(address, user, password)
            busy = false
            if (wrong == null) onClose() else error = wrong
        }
    }

    AlertDialog(
        onDismissRequest = onClose,
        icon = { PaintedIcon(ChippyIcons.Network) },
        title = { Text(stringResource(if (adding) R.string.add_share else R.string.sign_in)) },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (adding) {
                    OutlinedTextField(
                        value = address,
                        onValueChange = { address = it },
                        label = { Text(stringResource(R.string.share_address)) },
                        placeholder = { Text(stringResource(R.string.share_address_hint)) },
                        singleLine = true,
                        enabled = !busy,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next),
                        modifier = Modifier.fillMaxWidth().focusRequester(focus),
                    )
                } else {
                    Text(address, style = MaterialTheme.typography.bodyLarge)
                }
                OutlinedTextField(
                    value = user,
                    onValueChange = { user = it },
                    label = { Text(stringResource(R.string.share_user)) },
                    supportingText = { Text(stringResource(R.string.share_user_hint)) },
                    singleLine = true,
                    enabled = !busy,
                    keyboardOptions = KeyboardOptions(
                        autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Next,
                    ),
                    modifier = Modifier.fillMaxWidth().then(if (adding) Modifier else Modifier.focusRequester(focus)),
                )
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text(stringResource(R.string.share_password)) },
                    supportingText = { Text(stringResource(R.string.share_password_hint)) },
                    singleLine = true,
                    enabled = !busy,
                    visualTransformation = if (shown) VisualTransformation.None else PasswordVisualTransformation(),
                    trailingIcon = {
                        TextButton(onClick = { shown = !shown }, modifier = Modifier.padding(end = 4.dp)) {
                            Text(stringResource(if (shown) R.string.hide else R.string.show))
                        }
                    },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Go),
                    keyboardActions = KeyboardActions(onGo = { open() }),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (error.isNotEmpty()) {
                    Text(
                        error,
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.error,
                    )
                }
            }
        },
        confirmButton = {
            TextButton(onClick = ::open, enabled = !busy && address.isNotBlank()) {
                Text(stringResource(if (adding) R.string.add else R.string.sign_in))
            }
        },
        dismissButton = { TextButton(onClick = onClose) { Text(stringResource(R.string.cancel)) } },
    )
}
