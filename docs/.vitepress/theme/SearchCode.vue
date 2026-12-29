<script setup>
// The search has no place for a link when it finds nothing, so this puts one there.
import { onMounted, onUnmounted, ref, shallowRef } from "vue";

const place = shallowRef();
const url = ref("");
let observer;

function look() {
  const found = document.querySelector(".VPLocalSearchBox .no-results");
  place.value = found;
  if (!found) return;
  const words = found.querySelector("strong").textContent;
  url.value = `https://github.com/search?type=code&q=${encodeURIComponent(`repo:jdx/guichet ${words}`)}`;
}

onMounted(() => {
  observer = new MutationObserver(look);
  observer.observe(document.body, { childList: true, characterData: true, subtree: true });
});
onUnmounted(() => observer?.disconnect());
</script>

<template>
  <Teleport v-if="place" :to="place">
    <a class="search-code" :href="url">Search the code on GitHub</a>
  </Teleport>
</template>
