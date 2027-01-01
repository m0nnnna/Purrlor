//! What `/purr` sends.
use rand::seq::IndexedRandom;

const CATS: [&str; 8] = [
    r#" /\_/\
( o.o )
 > ^ <"#,
    r#" /\_/\
( ^.^ )
(")_(")"#,
    r#"  |\---/|
  | o_o |
   \_^_/"#,
    r#" /\___/\
(  =w=  )
 (")   (")"#,
    r#"  ,_     _,
  |\\___//|
  |=6   6=|
  \=._Y_.=/
   )  `  (    ,
  /       \  ((
  |       |   ))
 /| |   | |\_//
 \| |._.| |/-`
  '"'   '"'"#,
    r#"    /\_/\  (
   ( ^.^ ) _)
     \"/  (
   ( | | )
  (__d b__)"#,
    r#" |\__/,|   (`\
 |_ _  |.--.) )
 ( T   )     /
(((^_(((/(((_/"#,
    r#"   _._     _,-'""`-._
  (,-.`._,'(       |\`-/|
      `-.-' \ )-`( , o o)
            `-    \`_`"'-"#,
];

/// A cat, as a message that keeps its shape.
pub fn any() -> String {
    let cat = CATS.choose(&mut rand::rng()).copied().unwrap_or_default();
    format!("```\n{cat}\n```")
}
