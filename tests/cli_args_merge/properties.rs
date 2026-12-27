//! Property coverage for absent configuration sources.

use super::*;
use proptest::prelude::*;

proptest! {
    #[test]
    fn cli_values_survive_absent_env_and_file_sources(
        pr_reference in prop::option::of(
            (1u32..=9999).prop_map(|number| {
                format!("https://github.com/owner/repo/pull/{number}")
            })
        ),
        pr_files in prop::collection::vec("[a-z0-9_.-]{1,16}", 0..4),
        pr_show_outdated in any::<bool>(),
        issue_reference in (1u32..=9999).prop_map(|number| {
            format!("https://github.com/owner/repo/issues/{number}")
        }),
        resolve_reference in (1u32..=9999, 1u32..=9999).prop_map(|(pr, comment)| {
            format!("https://github.com/owner/repo/pull/{pr}#discussion_r{comment}")
        }),
        resolve_message in prop::option::of("[ -~]{0,24}"),
    ) {
        let pr = PrArgs {
            reference: pr_reference.clone(),
            files: pr_files.clone(),
            show_outdated: pr_show_outdated,
        };
        let pr_env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_PR_ENV)?;
        let merged_pr = pr
            .load_and_merge_with_env(pr_env.env())
            .expect("merge pr args without env or file settings");
        prop_assert_eq!(merged_pr.reference, pr_reference);
        prop_assert_eq!(merged_pr.files, pr_files);
        prop_assert_eq!(merged_pr.show_outdated, pr_show_outdated);

        let issue = IssueArgs {
            reference: Some(issue_reference.clone()),
        };
        let issue_env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_ISSUE_ENV)?;
        let merged_issue = issue
            .load_and_merge_with_env(issue_env.env())
            .expect("merge issue args without env or file settings");
        prop_assert_eq!(merged_issue.reference, Some(issue_reference));

        let resolve = ResolveArgs {
            reference: resolve_reference.clone(),
            message: resolve_message.clone(),
        };
        let resolve_env = MergeEnv::new(CONFIG_WITHOUT_SUBCOMMAND_SETTINGS, ABSENT_RESOLVE_ENV)?;
        let merged_resolve = resolve
            .load_and_merge_with_env(resolve_env.env())
            .expect("merge resolve args without env or file settings");
        prop_assert_eq!(merged_resolve.reference, resolve_reference);
        prop_assert_eq!(merged_resolve.message, resolve_message);
    }
}
