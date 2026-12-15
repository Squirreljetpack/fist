// -----------------------------------------------------------------------------
// Mocks to satisfy src/cli/types.rs dependencies
// -----------------------------------------------------------------------------
mod db {
    #[allow(non_camel_case_types)]
    #[derive(Debug, Copy, Clone, clap::ValueEnum)]
    pub enum DbTable {
        programs,
        files,
        dirs,
    }
}

mod lessfilter {
    #[derive(Default, Debug, Clone, Copy, clap::ValueEnum, strum::Display)]
    #[strum(serialize_all = "lowercase")]
    pub enum Preset {
        #[clap(alias = "p")]
        /// For the f:st preview pane.
        ///
        /// see [`matchmaker::preview`]
        Preview,
        #[default]
        #[clap(alias = "d")]
        /// For terminal display.
        Display,
        #[clap(alias = "x")]
        /// For terminal interaction/verbose display.
        Extended,
        #[clap(alias = "i")]
        /// Metadata/raw info.
        Info,
        #[clap(alias = "o")]
        /// System open.
        ///
        /// (By deferring to fs :open)
        Open,
        /// Alternate (custom) open
        Alternate,
        #[clap(alias = "e")]
        // For [`crate::run::FsAction::Advance`]
        Edit,
    }
}

mod run {
    pub mod policy {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, clap::ValueEnum)]
        pub enum UiTier {
            Restricted,
            Basic,
            Standard,
            Locked,
            #[default]
            Full,
        }

        impl std::fmt::Display for UiTier {
            fn fmt(
                &self,
                f: &mut std::fmt::Formatter<'_>,
            ) -> std::fmt::Result {
                f.write_str(match self {
                    Self::Restricted => "restricted",
                    Self::Basic => "basic",
                    Self::Standard => "standard",
                    Self::Locked => "locked",
                    Self::Full => "full",
                })
            }
        }
    }
}
