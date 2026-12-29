import { h } from "vue";
import { useData } from "vitepress";
import DefaultTheme from "vitepress/theme-without-fonts";
import NotFound from "./NotFound.vue";
import SearchCode from "./SearchCode.vue";
import "./style.css";

export default {
  extends: DefaultTheme,
  Layout: {
    setup() {
      const { frontmatter } = useData();
      return () => {
        const { early, example } = frontmatter.value;
        return h(DefaultTheme.Layout, null, {
          "home-hero-info-after": () => early && h("p", { class: "early", innerHTML: early }),
          "home-hero-image": example && (() => h("pre", { class: "example", tabindex: 0 }, example)),
          "not-found": () => h(NotFound),
          "layout-bottom": () => h(SearchCode),
        });
      };
    },
  },
};
