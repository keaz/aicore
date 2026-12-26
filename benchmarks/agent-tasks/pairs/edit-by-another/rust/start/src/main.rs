use parcels::{label, parcel};

fn main() {
    println!("{}", label::text(&parcel::parcel(800, 1)));
    println!("{}", label::text(&parcel::parcel(2000, 2)));
    println!("{}", label::text(&parcel::parcel(25000, 3)));
}
