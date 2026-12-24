#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BedrockGeneration {
    #[default]
    Normal,
    Paper1_18,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputMode {
    #[default]
    WorldSeed,
    StructureSeed,
}
