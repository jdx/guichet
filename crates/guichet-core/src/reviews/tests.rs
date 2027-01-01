use super::*;

/// A review by CodeRabbit in the layout that only repeats what has a thread. It has one
/// finding. The tests of the other crates use it too.
const REVIEW: &str = include_str!("review.md");

fn repeating(count: usize) -> String {
    let mark = "<!-- actionable-inline:0a1b -->\n";
    let entry = "- Line 7: Update the example, because\nof this:\nnothing.\n";
    REVIEW
        .replace("posted: [1]", &format!("posted: [{count}]"))
        .replace(mark, &mark.repeat(count))
        .replace(entry, &entry.repeat(count))
}

fn found(body: &str) -> bool {
    has_findings(body, true)
}

#[test]
fn a_review_can_only_repeat_its_threads() {
    assert!(!found(REVIEW));
    assert!(!found(&repeating(2)));
    assert_eq!((announced(REVIEW), announced(&repeating(2))), (1, 2));
    // A file can have any name.
    assert!(!found(&REVIEW.replace("src/example.rs", "docs/comments")));
    // The text of a finding can mention other kinds.
    assert!(!found(&REVIEW.replace("the example", "\"Outside diff\"")));
    // Someone has asked for a fix.
    assert!(!found(&REVIEW.replace("- [ ]", "- [x]")));
    // Only a review is written like this.
    assert!(has_findings(REVIEW, false));
}

#[test]
fn anything_else_in_a_review_can_be_a_finding() {
    let good = REVIEW;
    let kinds = [
        "Minor comments:",
        "Outside diff comments:",
        "Nitpick comments:",
        "Architecture findings:",
    ];
    for (kind, entry) in kinds
        .iter()
        .flat_map(|k| [(k, "- Line 1: Fix."), (k, "1. Fix.")])
    {
        let more = format!("\n---\n\n{kind}\nReview comments at @b.rs:\n{entry}\n\nAfter");
        let prompt = good.replace("\nAfter", &more);
        assert!(found(&prompt), "{kind}");
        // Without the line between them, and without a blank one.
        let prompt = prompt.replace("---\n", "");
        assert!(found(&prompt), "{kind}");
        let prompt = prompt.replace(&format!("\n\n\n{kind}"), &format!("\n{kind}"));
        assert!(prompt.contains(&format!("nothing.\n{kind}")), "{prompt}");
        assert!(found(&prompt), "{kind}");
    }
    let changes = [
        ("Inline comments:", "Something new:"),
        ("After applying", "Also rename it. After applying"),
        ("Treat finding", "Rename it. Treat finding"),
        ("ghpr\n", "ghpr\nAlso rename it.\n"),
        ("and validate.\n", "and validate.\nAlso rename it.\n"),
        ("posted: [1]", "posted: [2]"),
        ("posted: [1]", "posted: [0]"),
        ("posted: [1]", "posted: [some]"),
        (">)\n", ">) and one more\n"),
        ("#### Actionable comments posted", "#### Something new"),
        ("Prompt to fix issues", "Nitpicks"),
        ("Prompt to fix issues", "Additional comments</summary>"),
        ("on this review\n", "on this review\nAlso rename it.\n"),
        (
            "\n<details>",
            "\n<details>\n<summary>Outside diff</summary>\n</details>\n<details>",
        ),
        ("</details>\n", "</details>\n\nAlso rename it.\n"),
        (
            "</details>\n",
            "</details>\n<!-- a --> Also rename it. <!-- b -->\n",
        ),
        ("```\n\n</dd>", "```\nAlso rename it.\n</dd>"),
        ("```\n\n</dd>", "</dd>"),
        ("<!-- coderabbit-ai-generated:v1 -->", ""),
    ];
    for (from, to) in changes {
        let changed = good.replacen(from, to, 1);
        assert_ne!(changed, good, "{from}");
        assert!(found(&changed), "{from} -> {to}");
    }
}

#[test]
fn marks_in_a_thread_are_counted_outside_of_code() {
    let mark = "<!-- cr-indicator-types:potential_issue -->\n\n<!-- cr-comment:v1:0a -->";
    // CodeRabbit writes nothing else before it.
    assert_eq!(in_thread("<!-- cr-comment:v1:0a -->"), 0);
    assert_eq!(in_thread(&mark.replace("\n\n", "\nText.\n")), 0);
    assert_eq!(in_thread(&format!("A bug.\n{mark}\n{mark}")), 2);
    assert_eq!(in_thread(&format!("```\n{mark}\n```\n{mark}")), 1);
    // Only a fence of the same kind, and as long, ends the code.
    for (open, inside, close) in [
        ("~~~", "", "~~~"),
        ("~~~", "```", "~~~"),
        ("```rust", "~~~", "```"),
        ("````", "```", "````"),
        ("```", "```rust", "```"),
        ("```", "    ```", "````"),
        ("  ```", "", "  ```"),
        ("  ~~~", "    ~~~", "~~~"),
        ("~~~", "\t~~~", "~~~"),
        ("     ```", "", "     ```"),
        // This is code within a line.
        ("```a```\n```", "", "```"),
    ] {
        let body = format!("{open}\n{inside}\n{mark}\n{close}\n{mark}\r\n");
        assert_eq!(in_thread(&body), 1, "{body}");
        assert_eq!(hidden_lines(&body).count(), 2, "{body}");
    }
    // This isn't a fence outside of a list.
    for text in ["    ```", "\t~~~"] {
        let fence = text.trim();
        let body = format!("{mark}\n\n{text}\n\n{fence}\n{mark}\n{fence}\n");
        assert_eq!(in_thread(&body), 1, "{body}");
    }
    let list = format!("- One:\n\n    ```\n    code\n    ```\n\n{mark}");
    assert_eq!(in_thread(&list), 1);
    assert_eq!(in_thread(&format!("```\n{mark}")), 0);
    let indented = mark.replace("<!--", "    <!--");
    assert_eq!(in_thread(&format!("Text.\n\n{indented}")), 0);
    assert_eq!(in_thread(&format!("{mark} this.")), 0);
}

#[test]
fn only_a_clear_answer_of_coderabbit_is_agreement() {
    let reply = |text: &str| {
        format!(
            "<!-- coderabbit-ai-generated:v1 -->\n\n@me {text}\n\n<sub><i>An AI system.</i></sub>\n\n\
             <!-- This is an auto-generated reply by CodeRabbit -->\n"
        )
    };
    assert!(agrees(&reply("Thanks.\n\nReview thread resolved.")));
    for text in [
        "Thanks. I am not marking the finding as addressed yet.",
        "Thanks.",
        "Understood.\n\n<details>\n<summary>Learnings added</summary>\n</details>",
        "```\nReview thread resolved.\n```",
        "> Review thread resolved.",
        "Review thread resolved.\n\nOne case remains.",
    ] {
        assert!(!agrees(&reply(text)), "{text}");
    }
    assert!(!agrees("Thanks.\n\nReview thread resolved."));

    let limit = "You have exceeded the limit.\n\nCodeRabbit didn't process this message and won't \
                 process it later. Send it again after **12:00**.";
    let limit = reply("").replace("@me ", &format!("### Rate Limit Exceeded\n\n{limit}"));
    assert!(is_unread(&limit) && !agrees(&limit));
    assert!(!is_unread(
        &limit.replace("### Rate", "One case remains.\n\n### Rate")
    ));
    assert!(!is_unread(&limit.replace("didn't process", "processed")));
    assert!(!is_unread(
        &limit.replace("<!-- coderabbit-ai-generated:v1 -->", "")
    ));
}
