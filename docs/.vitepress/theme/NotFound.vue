<script setup>
import { VPButton } from "vitepress/theme-without-fonts";

const search = () => document.querySelector("#local-search button").click();
</script>

<template>
  <main class="missing">
    <slot />
    <h1>This page doesn't exist</h1>
    <p>It may have moved. Search for it, or start from the beginning.</p>
    <p class="actions">
      <VPButton text="Search" @click="search" />
      <VPButton text="Go to the home page" theme="alt" href="/" />
    </p>
  </main>
</template>
