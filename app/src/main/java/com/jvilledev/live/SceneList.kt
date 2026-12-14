package com.jvilledev.live

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * The scenes as the PC lists them: loose ones as tiles, and each group as a box of its own that a
 * tap on its name folds. [columns] is that of the grid this goes in.
 */
internal fun LazyGridScope.sceneList(state: StudioState, model: RemoteViewModel, columns: Int, tileHeight: Dp = 64.dp) {
    val studio = state.studioMode && state.studioReady
    val tile: @Composable (Scene, Modifier) -> Unit = { scene, modifier ->
        SceneTile(scene, next = studio && scene.id == state.editSceneId, height = tileHeight, modifier = modifier) {
            if (studio) model.previewScene(scene.id) else model.selectScene(scene.id)
        }
    }
    state.listed().forEach { line ->
        when (line) {
            is Listed.Loose -> item(key = line.scene.id) { tile(line.scene, Modifier) }
            is Listed.Grouped -> item(key = line.group.id, span = { GridItemSpan(maxLineSpan) }) {
                val folded = model.isFolded(line.group)
                // Folded, the name carries the marks of the scenes it hides.
                val onAir = folded && line.scenes.any { it.active }
                val next = folded && studio && line.scenes.any { it.id == state.editSceneId }
                Column(
                    Modifier.fillMaxWidth().border(1.dp, Track, RoundedCornerShape(18.dp)).padding(6.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    GroupHeader(line, folded, onAir, next) { model.toggleGroup(line.group) }
                    if (!folded) {
                        line.scenes.chunked(columns).forEach { row ->
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                row.forEach { tile(it, Modifier.weight(1f)) }
                                repeat(columns - row.size) { Spacer(Modifier.weight(1f)) }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun GroupHeader(line: Listed.Grouped, folded: Boolean, onAir: Boolean, next: Boolean, onClick: () -> Unit) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier
            .fillMaxWidth()
            .height(44.dp)
            .clip(shape)
            .border(2.dp, if (next) Warning else if (onAir) Accent else Background, shape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { stateDescription = if (folded) "Folded" else "Unfolded" }
            .padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(if (folded) Icons.chevronRight else Icons.chevronDown, null, Modifier.size(18.dp), tint = Muted)
        Text(
            line.group.name,
            color = Bright,
            fontSize = 14.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        if (onAir) Icon(Icons.broadcast, "On air", Modifier.size(18.dp), tint = Accent)
        Text(line.scenes.size.toString(), color = Muted, fontSize = 13.sp)
    }
}
