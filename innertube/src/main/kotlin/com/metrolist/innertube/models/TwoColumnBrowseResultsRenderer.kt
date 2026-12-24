package com.metrolist.innertube.models

import kotlinx.serialization.Serializable

@Serializable
data class TwoColumnBrowseResultsRenderer(
    val secondaryContents: SecondaryContents? = null,
    val tabs: List<Tabs.Tab>? = null
) {
    @Serializable
    data class SecondaryContents(
        val sectionListRenderer: SectionListRenderer? = null
    )

    @Serializable
    data class SectionListRenderer(
        val contents: List<Content>? = null,
        val continuations: List<Continuation>? = null,
    ) {
        @Serializable
        data class Content(
            val musicPlaylistShelfRenderer: MusicPlaylistShelfRenderer? = null,
            val musicShelfRenderer: MusicShelfRenderer? = null
        )
    }
}
