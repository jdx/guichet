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
      const { frontmatter, theme } = useData();
      const notice = () => {
        const { title, text } = theme.value.notice;
        return h("p", { class: "notice" }, [h("strong", title), " ", text]);
      };
      return () => {
        const { example } = frontmatter.value;
        return h(DefaultTheme.Layout, null, {
          "home-hero-info-after": notice,
          "doc-before": notice,
          "home-hero-image": example && (() => h("pre", { class: "example", tabindex: 0 }, example)),
          "not-found": () => h(NotFound, null, notice),
          "layout-bottom": () => h(SearchCode),
        });
      };
    },
  },
};
