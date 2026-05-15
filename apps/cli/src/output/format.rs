pub fn print_table(headers: &[&str], rows: &[Vec<String>]) {
    if rows.is_empty() {
        println!("No results.");
        return;
    }
    let mut col_widths: Vec<usize> = headers.iter().map(|h| h.len()).collect();
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i < col_widths.len() {
                col_widths[i] = col_widths[i].max(cell.len());
            }
        }
    }

    let sep: String = col_widths
        .iter()
        .map(|w| "-".repeat(*w + 2))
        .collect::<Vec<_>>()
        .join("+");

    println!("{}", sep);
    for (i, h) in headers.iter().enumerate() {
        print!(" {} ", h);
        if i < headers.len() - 1 {
            print!("|");
        }
    }
    println!();
    println!("{}", sep);

    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            print!(" {:width$} ", cell, width = col_widths[i]);
            if i < row.len() - 1 {
                print!("|");
            }
        }
        println!();
    }
    println!("{}", sep);
}
