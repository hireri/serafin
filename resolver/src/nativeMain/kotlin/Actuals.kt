@file:Suppress("MatchingDeclarationName")

package com.metrolist.innertubex.cipher

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.DelicateCoroutinesApi
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.newSingleThreadContext

// ponytail: the default 8 MiB thread stack; InnerTubeX asks Apple for 16 MiB, do the same here if the cipher ever overflows.
@OptIn(DelicateCoroutinesApi::class, ExperimentalCoroutinesApi::class)
internal actual val cipherDispatcher: CoroutineDispatcher = newSingleThreadContext("cipher")
